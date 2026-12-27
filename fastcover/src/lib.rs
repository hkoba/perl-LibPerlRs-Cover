//! LibPerlRs::Cover — experiment: collect statement and subroutine
//! coverage with libperl-rs and write it as a Devel::Cover 1.52
//! database, so that Devel::Cover's own `cover` reports on it.
//!
//! While the program runs, the only work is one table increment per
//! statement (`pp_nextstate` hook). Everything Devel::Cover does
//! through B / B::Deparse at the end of each process — finding the
//! subs, walking their op trees, numbering the statements — happens
//! here natively, in `_report`.

#![allow(non_snake_case)]
#![allow(static_mut_refs)]

mod out;

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::raw::c_char;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use libperl_rs::{
    opcode, perl_hook, xs_boot, xs_sub, Cop, Cv, CvOrigin, CvWalker, Op, OpFreeHook, Perl, Phase,
    PpHook, StashWalker, IV, OP,
};
use out::{map, V};

/// Name of the per-run file, i.e. Devel::Cover's database version.
const DB_FILE: &str = "cover.14";

// ---------------------------------------------------------------
// Run time: statement counts keyed by op address.

#[derive(Clone, Copy)]
struct Slot {
    addr: usize,
    count: u64,
}

struct Table {
    slots: Vec<Slot>,
    used: usize,
    shift: u32,
}

impl Table {
    fn new() -> Self {
        let bits = 12;
        Table { slots: vec![Slot { addr: 0, count: 0 }; 1 << bits], used: 0, shift: 64 - bits }
    }

    #[inline]
    fn index(&self, addr: usize) -> usize {
        ((addr as u64 >> 3).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> self.shift) as usize
    }

    #[inline]
    fn bump(&mut self, addr: usize) {
        let mask = self.slots.len() - 1;
        let mut i = self.index(addr);
        loop {
            let s = unsafe { self.slots.get_unchecked_mut(i) };
            if s.addr == addr {
                s.count += 1;
                return;
            }
            if s.addr == 0 {
                *s = Slot { addr, count: 1 };
                self.used += 1;
                if self.used * 2 > self.slots.len() {
                    self.grow();
                }
                return;
            }
            i = (i + 1) & mask;
        }
    }

    #[cold]
    fn grow(&mut self) {
        let old = std::mem::take(&mut self.slots);
        self.shift -= 1;
        self.slots = vec![Slot { addr: 0, count: 0 }; old.len() * 2];
        let mask = self.slots.len() - 1;
        for s in old.into_iter().filter(|s| s.addr != 0) {
            let mut i = self.index(s.addr);
            while self.slots[i].addr != 0 {
                i = (i + 1) & mask;
            }
            self.slots[i] = s;
        }
    }

    fn find(&self, addr: usize) -> Option<usize> {
        let mask = self.slots.len() - 1;
        let mut i = self.index(addr);
        loop {
            let s = &self.slots[i];
            if s.addr == addr {
                return Some(i);
            }
            if s.addr == 0 {
                return None;
            }
            i = (i + 1) & mask;
        }
    }

    fn get(&self, addr: usize) -> u64 {
        self.find(addr).map_or(0, |i| self.slots[i].count)
    }

    fn reset(&mut self) {
        for s in &mut self.slots {
            s.count = 0;
        }
    }

    /// The op at `addr` is being freed: whatever is compiled at this
    /// address next is a different statement.
    fn forget(&mut self, addr: usize) {
        if let Some(i) = self.find(addr) {
            self.slots[i].count = 0;
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Format {
    Json,
    Sereal,
}

struct State {
    table: Table,
    /// Directory the program was started in; file names in the
    /// database are relative to it.
    dir: PathBuf,
    db: PathBuf,
    format: Format,
    /// Library directories whose files are not reported, each with a
    /// trailing slash.
    inc: Vec<Vec<u8>>,
    blib: bool,
    start: f64,
    script: String,
    os: String,
    perl_version: String,
    /// The INIT and END blocks, each with a reference of ours: perl
    /// takes them off its lists as it runs them.
    inits: Vec<Cv>,
    ends: Vec<Cv>,
    /// Subs of reported files as they were when the main program
    /// started, each with a reference of ours: a sub the program
    /// later redefines or deletes is still reported.
    kept: Vec<Cv>,
    done: bool,
}

static mut ST: Option<State> = None;
static NEXTSTATE: PpHook = PpHook::new();
static PADRANGE: PpHook = PpHook::new();
static EXEC: PpHook = PpHook::new();
static OPFREE: OpFreeHook = OpFreeHook::new();

#[perl_hook]
fn rs_nextstate(perl: &Perl) -> *mut OP {
    unsafe {
        if let Some(st) = ST.as_mut() {
            st.table.bump(perl.current_op().unwrap_unchecked().as_ptr() as usize);
        }
        NEXTSTATE.call_original(perl)
    }
}

/// `my ($a, $b); my $c; my @d;` — one padrange op does the work of
/// several statements, and perl no longer runs their nextstates.
/// Count them here, the way Devel::Cover does.
#[perl_hook]
fn rs_padrange(perl: &Perl) -> *mut OP {
    unsafe {
        if let Some(st) = ST.as_mut() {
            let op = perl.current_op().unwrap_unchecked();
            let next = op.next().map_or(std::ptr::null_mut(), |o| o.as_ptr());
            let nextstate = opcode::OP_NEXTSTATE as u32;
            let mut skipped = [0usize; 8];
            let mut n = 0;
            let mut cur = op.sibling();
            for _ in 0..64 {
                let Some(o) = cur else { break };
                if o.as_ptr() == next {
                    break;
                }
                let t = o.op_type_raw();
                if t == opcode::OP_ENTERSUB as u32 {
                    n = 0; // a padrange that prepares a sub call
                    break;
                }
                if t == nextstate && n < skipped.len() {
                    skipped[n] = o.as_ptr() as usize;
                    n += 1;
                }
                cur = o.next();
            }
            for &addr in &skipped[..n] {
                st.table.bump(addr);
            }
        }
        PADRANGE.call_original(perl)
    }
}

/// `exec` replaces the process, so no END block will run: report now.
#[perl_hook]
fn rs_exec(perl: &Perl) -> *mut OP {
    unsafe {
        if let Some(st) = ST.as_mut()
            && !st.done
        {
            let _ = Report::new(perl, st).run();
            // Should the exec fail, the END block reports the rest.
            st.table.reset();
            st.start = now();
        }
        EXEC.call_original(perl)
    }
}

#[perl_hook]
fn rs_opfree(perl: &Perl, op: *mut OP) {
    unsafe {
        if Op::from_raw_unchecked(op).op_type_raw() == opcode::OP_NEXTSTATE as u32
            && let Some(st) = ST.as_mut()
        {
            st.table.forget(op as usize);
        }
        OPFREE.call_previous(perl, op)
    }
}

/// With LIBPERLRS_COVER_TIMING set, say how long a phase took.
fn timing(what: &str, since: f64) {
    if std::env::var_os("LIBPERLRS_COVER_TIMING").is_some() {
        eprintln!("LibPerlRs::Cover: {what} {:.2} ms", (now() - since) * 1000.0);
    }
}

fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

/// Start collecting. Returns an error message, or "".
#[xs_sub]
fn _start(
    my_perl: &Perl,
    db: &str,
    format: &str,
    inc: &str,
    blib: IV,
    script: &str,
    os: &str,
    perl_version: &str,
) -> String {
    unsafe {
        if ST.is_some() {
            return String::new();
        }
    }
    let format = match format {
        "JSON" => Format::Json,
        "Sereal" => Format::Sereal,
        other => return format!("DB format {other} is not supported (JSON or Sereal)"),
    };
    let dir = match std::env::current_dir() {
        Ok(d) => d,
        Err(e) => return format!("can't get the current directory: {e}"),
    };
    let db = dir.join(db);
    if let Err(e) = fs::create_dir_all(&db) {
        return format!("can't mkdir {}: {e}", db.display());
    }
    let db = fs::canonicalize(&db).unwrap_or(db);

    let mut incs = Vec::new();
    for p in inc.split('\n').filter(|p| !p.is_empty() && *p != ".") {
        let Ok(p) = fs::canonicalize(p) else { continue };
        if !p.is_dir() || p.starts_with(&dir) {
            continue; // a library inside the project is code under test
        }
        let mut b = p.as_os_str().as_bytes().to_vec();
        b.push(b'/');
        if !incs.contains(&b) {
            incs.push(b);
        }
    }

    unsafe {
        ST = Some(State {
            table: Table::new(),
            dir,
            db,
            format,
            inc: incs,
            blib: blib != 0,
            start: now(),
            script: script.to_string(),
            os: os.to_string(),
            perl_version: perl_version.to_string(),
            inits: Vec::new(),
            ends: Vec::new(),
            kept: Vec::new(),
            done: false,
        });
        // BEGIN and CHECK blocks are freed after they ran unless
        // perl is told to keep them.
        my_perl.save_begin_blocks(true);
        NEXTSTATE.install(my_perl, opcode::OP_NEXTSTATE, rs_nextstate);
        PADRANGE.install(my_perl, opcode::OP_PADRANGE, rs_padrange);
        EXEC.install(my_perl, opcode::OP_EXEC, rs_exec);
        OPFREE.install(my_perl, rs_opfree);
    }
    String::new()
}

/// Called from this module's INIT block, the first to run: remember
/// the INIT and END blocks before perl takes them off its lists, and
/// the subs of the reported files before the program can replace
/// them.
#[xs_sub]
fn _snapshot(my_perl: &Perl) {
    let Some(st) = (unsafe { ST.as_mut() }) else { return };
    let t0 = now();
    st.inits = my_perl.special_blocks(Phase::Init).iter().map(Cv::refcnt_inc).collect();
    st.ends = my_perl.special_blocks(Phase::End).iter().map(Cv::refcnt_inc).collect();

    let mut kept = Vec::new();
    let mut report = Report::new(my_perl, st);
    StashWalker::new(my_perl).walk_cvs("main", &mut |cv| {
        if !cv.is_xsub()
            && let Some(cop) = cv.first_cop(my_perl)
            && report.locate(cop).is_some()
        {
            kept.push(cv.refcnt_inc());
        }
    });
    st.kept = kept;
    timing("INIT", t0);
}

/// Called from this module's END block, the last to run. Returns an
/// error message, or "".
#[xs_sub]
fn _report(my_perl: &Perl) -> String {
    let Some(st) = (unsafe { ST.as_mut() }) else { return String::new() };
    if std::mem::replace(&mut st.done, true) {
        return String::new();
    }
    let t0 = now();
    let result = Report::new(my_perl, st).run();
    timing("END", t0);
    match result {
        Ok(()) => String::new(),
        Err(e) => e,
    }
}

// ---------------------------------------------------------------
// End of the process: find the code, number its statements, write.

/// One sub (or the main program, or a phase block) as far as one
/// file is concerned: the unit Devel::Cover's structure files record
/// the start offsets of.
struct Unit {
    line: u32,
    name: String,
    /// Call count, when the unit is listed under the subroutine
    /// criterion.
    sub: Option<u64>,
    /// (line, count) of each statement, in op tree order.
    stmts: Vec<(u32, u64)>,
}

struct FileEntry {
    /// Name as stored in the database: relative to the start
    /// directory when inside it.
    norm: Vec<u8>,
    abs: PathBuf,
    units: Vec<Unit>,
}

/// What a COP's file name resolves to.
#[derive(Clone, Copy)]
struct Loc {
    file: usize,
    /// Set when the name is an eval's, "(eval N)[file:line]": every
    /// statement of the eval counts for the line the eval is on.
    line: Option<u32>,
}

struct Report<'a> {
    perl: &'a Perl,
    st: &'a State,
    files: Vec<FileEntry>,
    by_name: HashMap<Vec<u8>, Option<Loc>>,
    last_ptr: *const c_char,
    last_loc: Option<Loc>,
    seen_root: HashSet<usize>,
    named_roots: HashSet<usize>,
}

/// "(eval 12)[lib/Foo.pm:34]" -> ("lib/Foo.pm", 34)
fn eval_origin(name: &[u8]) -> Option<(&[u8], u32)> {
    let rest = name.strip_prefix(b"(eval ")?;
    let digits = rest.iter().take_while(|c| c.is_ascii_digit()).count();
    let rest = rest[digits..].strip_prefix(b")[")?;
    if digits == 0 {
        return None;
    }
    // greedy "(.*):(\d+)\]" — the last ":digits]" in the name
    let mut end = rest.len();
    while let Some(close) = rest[..end].iter().rposition(|&c| c == b']') {
        let num_start = rest[..close].iter().rposition(|c| !c.is_ascii_digit()).map_or(0, |i| i + 1);
        if num_start < close && num_start > 0 && rest[num_start - 1] == b':' {
            let line = std::str::from_utf8(&rest[num_start..close]).ok()?.parse().ok()?;
            return Some((&rest[..num_start - 1], line));
        }
        end = close;
    }
    None
}

/// B::Deparse's `is_scope`.
fn is_scope(op: Op) -> bool {
    match op.opcode() {
        Some(opcode::OP_LEAVE | opcode::OP_SCOPE | opcode::OP_LINESEQ) => true,
        Some(opcode::OP_NULL) => op
            .first()
            .is_some_and(|f| f.opcode() == Some(opcode::OP_ENTER) || is_scope(f)),
        _ => false,
    }
}

/// When `op` is the `elsif` part of an if statement (B::Deparse's
/// `is_ifelse_cont`), the nextstate perl puts in front of its
/// condition to get the line number right. Devel::Cover does not
/// take that one for a statement.
fn elsif_cop(op: Op) -> Option<Op> {
    let logop = op.first()?;
    if !matches!(logop.opcode(), Some(opcode::OP_AND | opcode::OP_COND_EXPR)) {
        return None;
    }
    let cond = logop.first()?;
    if !is_scope(cond.sibling()?) || cond.opcode() != Some(opcode::OP_LINESEQ) {
        return None;
    }
    cond.first()
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

impl<'a> Report<'a> {
    fn new(perl: &'a Perl, st: &'a State) -> Self {
        Report {
            perl,
            st,
            files: Vec::new(),
            by_name: HashMap::new(),
            last_ptr: std::ptr::null(),
            last_loc: None,
            seen_root: HashSet::new(),
            named_roots: HashSet::new(),
        }
    }

    /// Devel::Cover's `use_file` + `normalised_file` for its default
    /// options: is this a file to report on, and under which name.
    fn resolve(&mut self, raw: &[u8]) -> Option<Loc> {
        if let Some(loc) = self.by_name.get(raw) {
            return *loc;
        }
        let mut name = raw;
        let mut line = None;
        while let Some((inner, l)) = eval_origin(name) {
            name = inner;
            line = Some(l);
        }
        let loc = self.file_id(name).map(|file| Loc { file, line });
        self.by_name.insert(raw.to_vec(), loc);
        loc
    }

    fn file_id(&mut self, name: &[u8]) -> Option<usize> {
        let name = match name.windows(17).position(|w| w == b" (autosplit into ") {
            Some(i) => &name[..i],
            None => name,
        };
        if name.is_empty() || contains(name, b"(eval ") {
            return None;
        }
        // A relative name is relative to where the program was when
        // it loaded the file; that is not recorded, so try where it
        // started and where it is now.
        let mut path = self.st.dir.join(OsStr::from_bytes(name));
        if fs::symlink_metadata(&path).is_err()
            && let Ok(cwd) = std::env::current_dir()
        {
            path = cwd.join(OsStr::from_bytes(name));
        }
        let meta = fs::symlink_metadata(&path).ok()?;
        // Like Devel::Cover: a symbolic link keeps its own name.
        let abs = if meta.file_type().is_symlink() {
            fs::metadata(&path).ok()?;
            path
        } else {
            fs::canonicalize(&path).ok()?
        };
        let norm: Vec<u8> = match abs.strip_prefix(&self.st.dir) {
            Ok(rel) => rel.as_os_str().as_bytes().to_vec(),
            Err(_) => abs.as_os_str().as_bytes().to_vec(),
        };
        if let Some(i) = self.files.iter().position(|f| f.norm == norm) {
            return Some(i);
        }
        if contains(&norm, b"/Devel/Cover.")
            || contains(&norm, b"/Devel/Cover/")
            || contains(&norm, b"LibPerlRs/Cover.pm")
        {
            return None;
        }
        if self.st.blib && (norm.starts_with(b"t/") || norm.ends_with(b".t") || norm == b"test.pl")
        {
            return None;
        }
        if self.st.inc.iter().any(|inc| norm.starts_with(inc)) {
            return None;
        }
        self.files.push(FileEntry { norm, abs, units: Vec::new() });
        Some(self.files.len() - 1)
    }

    /// File and line of a COP, when it is in a file to report on.
    fn locate(&mut self, cop: Cop) -> Option<(usize, u32)> {
        let ptr = cop.file_ptr();
        let loc = if ptr == self.last_ptr {
            self.last_loc
        } else {
            let loc = match cop.file_cstr() {
                Some(name) => self.resolve(name.to_bytes()),
                None => None,
            };
            self.last_ptr = ptr;
            self.last_loc = loc;
            loc
        }?;
        Some((loc.file, loc.line.unwrap_or_else(|| cop.line())))
    }

    /// The statements of one op tree, in tree order, as Devel::Cover
    /// 1.52 picks them.
    fn statements(&mut self, root: Op) -> Vec<(usize, u32, u64)> {
        let mut found = Vec::new();
        // nextstates in front of elsif conditions
        let mut not_statements: Vec<*mut OP> = Vec::new();
        // Op::walk also goes into the replacement code of s///e.
        for op in root.walk() {
            // A statement the optimiser removed is still listed (B
            // classes an ex-nextstate as a COP). It never runs.
            let was = op.nulled_opcode();
            let removed = op.opcode() == Some(opcode::OP_NULL);
            let t = if removed { was } else { op.opcode() };
            if matches!(t, Some(opcode::OP_NEXTSTATE | opcode::OP_DBSTATE)) {
                // A statement nothing follows — the closing brace of
                // a block, say — is not one.
                if op.next().and_then(|n| n.next()).is_some()
                    && !not_statements.contains(&op.as_ptr())
                {
                    let cop = unsafe { Cop::from_raw_unchecked(op.as_ptr() as *const _) };
                    if let Some((file, line)) = self.locate(cop) {
                        let count =
                            if removed { 0 } else { self.st.table.get(op.as_ptr() as usize) };
                        found.push((file, line, count));
                    }
                }
            }
            if removed && let Some(cop) = elsif_cop(op) {
                not_statements.push(cop.as_ptr());
            }
        }
        found
    }

    /// The op Devel::Cover's `sub_info` takes as the start of a sub.
    fn sub_start(root: Op) -> Option<Op> {
        let lineseq = root.first()?;
        let Some(mut start) = lineseq.first() else {
            // completely empty sub: sub empty { }
            return (lineseq.opcode() == Some(opcode::OP_NEXTSTATE)).then_some(lineseq);
        };
        // signatures
        if start.opcode() == Some(opcode::OP_NULL)
            && let Some(inner) = start.first()
            && inner.opcode() == Some(opcode::OP_LINESEQ)
            && let Some(cop) = inner.first()
            && cop.opcode() == Some(opcode::OP_NEXTSTATE)
        {
            start = cop;
        }
        Some(start)
    }

    fn sub_name(&self, cv: Cv) -> String {
        let name = match cv.names(self.perl) {
            Some((_, name)) => name,
            None => return "--unknown--".to_string(),
        };
        if name.starts_with("__ANON__[") {
            return "__ANON__".to_string();
        }
        name.replace(['\t', '\n'], " ")
    }

    fn add_units(&mut self, home: Option<(usize, u32, String, Option<u64>)>, stmts: Vec<(usize, u32, u64)>) {
        let mut per_file: Vec<(usize, Vec<(u32, u64)>)> = Vec::new();
        for (file, line, count) in stmts {
            match per_file.iter_mut().find(|(f, _)| *f == file) {
                Some((_, v)) => v.push((line, count)),
                None => per_file.push((file, vec![(line, count)])),
            }
        }
        let (home_file, line, name, sub) = match home {
            Some((f, l, n, s)) => (Some(f), l, n, s),
            None => (None, 0, String::new(), None),
        };
        if let Some(f) = home_file
            && !per_file.iter().any(|(pf, _)| *pf == f)
        {
            per_file.push((f, Vec::new())); // a sub without statements is still a sub
        }
        for (file, stmts) in per_file {
            let unit = if Some(file) == home_file {
                Unit { line, name: name.clone(), sub, stmts }
            } else {
                // statements that a "#line" directive puts in another file
                let from = home_file.map_or(String::new(), |f| {
                    String::from_utf8_lossy(&self.files[f].norm).into_owned()
                });
                Unit { line, name: format!("{name} <{from}>"), sub: None, stmts }
            };
            self.files[file].units.push(unit);
        }
    }

    /// One CV and, through its pad, the anonymous subs written in it.
    ///
    /// Devel::Cover 1.52 lists under the subroutine criterion the
    /// named subs, the phase blocks, and the anonymous subs directly
    /// inside a named sub or the main program; the statements of
    /// deeper ones are reported, the subs themselves are not.
    fn cv(&mut self, cv: Cv, origin: CvOrigin) {
        // A walker of its own for each starting point: code is told
        // apart by op tree here (closures made from one `sub {...}`
        // are separate CVs sharing a tree), not by CV as the walker
        // does, and a nested sub skipped below has to be found again
        // from the named sub it belongs to.
        let mut nodes = Vec::new();
        CvWalker::new(self.perl).visit_tree(cv, origin, &mut |node| nodes.push(*node));
        // Nodes come parents first: while this is set, the nodes
        // deeper than it are inside a sub that was skipped.
        let mut skip_below: Option<usize> = None;
        for node in nodes {
            if skip_below.is_some_and(|d| node.depth > d) {
                continue;
            }
            skip_below = None;
            if node.depth == 0 {
                let root = match origin {
                    CvOrigin::Main => self.perl.main_root(),
                    _ => node.cv.root_op(),
                };
                if let Some(root) = root
                    && self.seen_root.insert(root.as_ptr() as usize)
                {
                    if origin == CvOrigin::Main {
                        let stmts = self.statements(root);
                        self.add_units(None, stmts);
                    } else {
                        self.sub(node.cv, root, true);
                    }
                }
                continue;
            }
            let Some(root) = node.cv.root_op() else { continue };
            let addr = root.as_ptr() as usize;
            // A named sub's code is reported with that sub; code
            // seen before is not reported twice.
            if self.named_roots.contains(&addr) || !self.seen_root.insert(addr) {
                skip_below = Some(node.depth);
                continue;
            }
            let listed = node.depth == 1 && matches!(origin, CvOrigin::Main | CvOrigin::Named);
            self.sub(node.cv, root, listed);
        }
    }

    fn sub(&mut self, cv: Cv, root: Op, listed: bool) {
        let nextstate = opcode::OP_NEXTSTATE as u32;
        let start = Self::sub_start(root)
            .filter(|s| s.op_type_raw() == nextstate || s.op_type_raw() == opcode::OP_DBSTATE as u32);
        let Some(start) = start else {
            // No statement to locate the sub by: report what is
            // inside, without a subroutine entry.
            let stmts = self.statements(root);
            self.add_units(None, stmts);
            return;
        };
        let cop = unsafe { Cop::from_raw_unchecked(start.as_ptr() as *const _) };
        let Some((file, line)) = self.locate(cop) else { return };
        let name = self.sub_name(cv);
        let sub = listed.then(|| self.st.table.get(start.as_ptr() as usize));
        let stmts = self.statements(root);
        self.add_units(Some((file, line, name, sub)), stmts);
    }

    fn run(mut self) -> Result<(), String> {
        let perl = self.perl;

        // Named subs, in an order that does not depend on hash order.
        let mut named: Vec<(Cv, Op)> = Vec::new();
        StashWalker::new(perl).walk_cvs("main", &mut |cv| {
            if !cv.is_xsub()
                && let Some(root) = cv.root_op()
            {
                named.push((cv, root));
            }
        });
        let in_stash: HashSet<usize> = named.iter().map(|(cv, _)| cv.as_ptr() as usize).collect();
        for &cv in &self.st.kept {
            if !in_stash.contains(&(cv.as_ptr() as usize))
                && let Some(root) = cv.root_op()
            {
                named.push((cv, root));
            }
        }
        let mut keyed: Vec<(Vec<u8>, u32, String, Cv, Op)> = named
            .into_iter()
            .map(|(cv, root)| {
                let (file, line) = match cv.first_cop(perl) {
                    Some(cop) => (
                        cop.file_cstr().map_or(Vec::new(), |f| f.to_bytes().to_vec()),
                        cop.line(),
                    ),
                    None => (Vec::new(), 0),
                };
                (file, line, self.sub_name(cv), cv, root)
            })
            .collect();
        keyed.sort_by(|a, b| (&a.0, a.1, &a.2).cmp(&(&b.0, b.1, &b.2)));
        self.named_roots = keyed.iter().map(|k| k.4.as_ptr() as usize).collect();

        if let Some(main) = perl.main_cv() {
            self.cv(main, CvOrigin::Main);
        }
        let mut phase: Vec<(Cv, Phase)> = Vec::new();
        phase.extend(perl.special_blocks(Phase::Begin).into_iter().map(|cv| (cv, Phase::Begin)));
        phase.extend(perl.special_blocks(Phase::Check).into_iter().map(|cv| (cv, Phase::Check)));
        phase.extend(self.st.inits.iter().map(|&cv| (cv, Phase::Init)));
        phase.extend(self.st.ends.iter().map(|&cv| (cv, Phase::End)));
        // END blocks declared after the INIT phase
        phase.extend(perl.special_blocks(Phase::End).into_iter().map(|cv| (cv, Phase::End)));
        for (cv, phase) in phase {
            self.cv(cv, CvOrigin::Phase(phase));
        }
        for (_, _, _, cv, _) in keyed {
            self.cv(cv, CvOrigin::Named);
        }

        self.write()
    }

    fn write(self) -> Result<(), String> {
        let st = self.st;
        let structure_dir = st.db.join("structure");
        fs::create_dir_all(&structure_dir)
            .map_err(|e| format!("can't mkdir {}: {e}", structure_dir.display()))?;

        let mut counts = Vec::new();
        let mut digests = Vec::new();
        let mut vecs = Vec::new();
        // Devel::Cover takes a file's digest when it meets its first
        // statement: a file without statements is not reported.
        for file in self.files.iter().filter(|f| f.units.iter().any(|u| !u.stmts.is_empty())) {
            let Ok(content) = fs::read(&file.abs) else { continue };
            let digest = out::md5_hex(&content);
            let (statement, subroutine) = layout(st, &structure_dir, &digest, file)?;

            let mut count = Vec::new();
            let mut vec = Vec::new();
            for (name, c) in [("statement", &statement), ("subroutine", &subroutine)] {
                if c.is_empty() {
                    continue;
                }
                count.push((name.as_bytes().to_vec(), V::ints(c.iter().copied())));
                let mut bits = vec![0u8; c.len().div_ceil(8)];
                for (i, &n) in c.iter().enumerate() {
                    if n > 0 {
                        bits[i / 8] |= 1 << (i % 8);
                    }
                }
                vec.push((
                    name.as_bytes().to_vec(),
                    map([("size", V::Int(c.len() as u64)), ("vec", V::Str(bits))]),
                ));
            }
            counts.push((file.norm.clone(), V::Map(count)));
            vecs.push((file.norm.clone(), V::Map(vec)));
            digests.push((file.norm.clone(), V::str(&digest)));
        }

        let finish = now();
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
        let id = format!("{}.{}.{:05}", finish as u64, std::process::id(), nanos % 65536);
        let body = map([
            ("OS", V::str(&st.os)),
            ("collected", V::Arr(vec![V::str("statement"), V::str("subroutine")])),
            ("count", V::Map(counts)),
            ("digests", V::Map(digests)),
            ("dir", V::str(st.dir.as_os_str().as_bytes())),
            ("finish", V::Float(finish)),
            ("name", V::Null),
            ("perl", V::str(&st.perl_version)),
            ("run", V::str(&st.script)),
            ("start", V::Float(st.start)),
            ("vec", V::Map(vecs)),
            ("version", V::Null),
        ]);
        let db = map([("runs", V::Map(vec![(id.as_bytes().to_vec(), body)]))]);
        let run_dir = st.db.join("runs").join(&id);
        fs::create_dir_all(&run_dir).map_err(|e| format!("can't mkdir {}: {e}", run_dir.display()))?;
        let path = run_dir.join(DB_FILE);
        fs::write(&path, encode(st.format, &db)).map_err(|e| format!("can't write {}: {e}", path.display()))
    }
}

fn encode(format: Format, v: &V) -> Vec<u8> {
    let mut out = Vec::new();
    match format {
        Format::Json => out::json(v, &mut out),
        Format::Sereal => out::sereal(v, &mut out),
    }
    out
}

// ---------------------------------------------------------------
// The structure of a file: which statement and which sub sits at
// which index of the count arrays.
//
// A count array has no keys, only positions, so every process that
// reports on a file has to agree on them. Devel::Cover reads all the
// structure files back at the end of each process to do that. Here
// the agreement is kept in a small text file next to each structure
// file ("<digest>.units": Devel::Cover skips names with a dot), which
// lists the units — subs — seen so far with the lines of their
// statements. A process finds its units there, appends the ones that
// are new, and rewrites the structure file only in that case.

struct StoredUnit {
    line: u32,
    name: String,
    listed: bool,
    lines: Vec<u32>,
}

fn parse_units(text: &str) -> Vec<StoredUnit> {
    let mut units = Vec::new();
    for l in text.lines() {
        let mut f = l.splitn(5, '\t');
        if f.next() != Some("u") {
            continue;
        }
        let (Some(line), Some(listed), Some(lines), Some(name)) = (f.next(), f.next(), f.next(), f.next())
        else {
            continue;
        };
        units.push(StoredUnit {
            line: line.parse().unwrap_or(0),
            name: name.to_string(),
            listed: listed == "1",
            lines: lines.split(',').filter_map(|n| n.parse().ok()).collect(),
        });
    }
    units
}

/// Place the units of `file` and return its (statement, subroutine)
/// count arrays.
fn layout(
    st: &State,
    structure_dir: &Path,
    digest: &str,
    file: &FileEntry,
) -> Result<(Vec<u64>, Vec<u64>), String> {
    let side_path = structure_dir.join(format!("{digest}.units"));
    let err = |e: std::io::Error| format!("{}: {e}", side_path.display());
    let mut side =
        fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&side_path).map_err(err)?;
    side.lock().map_err(err)?;
    let mut text = String::new();
    side.read_to_string(&mut text).map_err(err)?;
    let mut stored = parse_units(&text);
    let known = stored.len();

    // Where each stored unit starts.
    let mut by_key: HashMap<(u32, &str), Vec<usize>> = HashMap::new();
    for (i, u) in stored.iter().enumerate() {
        by_key.entry((u.line, u.name.as_str())).or_default().push(i);
    }
    let mut claimed = vec![false; known];
    let mut placed: Vec<usize> = Vec::with_capacity(file.units.len());
    let mut added: Vec<StoredUnit> = Vec::new();
    for unit in &file.units {
        let same = |s: &StoredUnit| {
            s.listed == unit.sub.is_some()
                && s.lines.len() == unit.stmts.len()
                && s.lines.iter().zip(&unit.stmts).all(|(a, b)| *a == b.0)
        };
        let hit = by_key
            .get(&(unit.line, unit.name.as_str()))
            .and_then(|c| c.iter().copied().find(|&i| !claimed[i] && same(&stored[i])));
        match hit {
            Some(i) => {
                claimed[i] = true;
                placed.push(i);
            }
            None => {
                placed.push(known + added.len());
                added.push(StoredUnit {
                    line: unit.line,
                    name: unit.name.clone(),
                    listed: unit.sub.is_some(),
                    lines: unit.stmts.iter().map(|s| s.0).collect(),
                });
            }
        }
    }
    drop(by_key);
    let changed = !added.is_empty();
    stored.extend(added);

    let mut stmt_start = Vec::with_capacity(stored.len());
    let mut sub_index = Vec::with_capacity(stored.len());
    let (mut n_stmt, mut n_sub) = (0usize, 0usize);
    for u in &stored {
        stmt_start.push(n_stmt);
        sub_index.push(n_sub);
        n_stmt += u.lines.len();
        n_sub += u.listed as usize;
    }

    let mut statement = vec![0u64; n_stmt];
    let mut subroutine = vec![0u64; n_sub];
    for (unit, &i) in file.units.iter().zip(&placed) {
        for (k, s) in unit.stmts.iter().enumerate() {
            statement[stmt_start[i] + k] += s.1;
        }
        if let Some(calls) = unit.sub {
            subroutine[sub_index[i]] += calls;
        }
    }

    if changed {
        // The structure file first: a process that finds the units
        // listed must find the structure too.
        let mut starts: Vec<(Vec<u8>, V)> = Vec::new();
        starts.push((
            b"-1".to_vec(),
            map([(
                "__COVER__",
                V::Arr(vec![map([
                    ("statement", V::Int(n_stmt as u64)),
                    ("subroutine", V::Int(n_sub as u64)),
                ])]),
            )]),
        ));
        let mut entries = vec![
            ("digest", V::str(digest)),
            ("file", V::Str(file.norm.clone())),
            ("start", V::Map(starts)),
        ];
        if n_stmt > 0 {
            entries.push((
                "statement",
                V::ints(stored.iter().flat_map(|u| u.lines.iter().map(|&l| l as u64))),
            ));
        }
        if n_sub > 0 {
            entries.push((
                "subroutine",
                V::Arr(
                    stored
                        .iter()
                        .filter(|u| u.listed)
                        .map(|u| V::Arr(vec![V::Int(u.line as u64), V::str(&u.name)]))
                        .collect(),
                ),
            ));
        }
        let structure = V::Map(entries.into_iter().map(|(k, v)| (k.as_bytes().to_vec(), v)).collect());
        let tmp = structure_dir.join(format!(".{digest}.{}", std::process::id()));
        let dst = structure_dir.join(digest);
        fs::write(&tmp, encode(st.format, &structure)).map_err(|e| format!("{}: {e}", tmp.display()))?;
        fs::rename(&tmp, &dst).map_err(|e| format!("{}: {e}", dst.display()))?;

        let mut text = String::from("LibPerlRs::Cover units 1\n");
        for u in &stored {
            let lines: Vec<String> = u.lines.iter().map(|l| l.to_string()).collect();
            text.push_str(&format!("u\t{}\t{}\t{}\t{}\n", u.line, u.listed as u8, lines.join(","), u.name));
        }
        side.set_len(0).map_err(err)?;
        side.seek(SeekFrom::Start(0)).map_err(err)?;
        side.write_all(text.as_bytes()).map_err(err)?;
    }
    Ok((statement, subroutine))
}

xs_boot! {
    package = "LibPerlRs::Cover";
    subs = [_start, _snapshot, _report];
}
