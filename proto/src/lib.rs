//! Feasibility prototype for "Devel::Cover's END-phase scan in Rust".
//!
//! `CoverProto::scan($prefix)` does, natively, the part of Devel::Cover
//! that `check_files` + `get_cover` do through B / B::Deparse in Perl:
//! enumerate every sub in the symbol table, keep the ones whose first
//! COP lies in a wanted file, and walk their op trees finding the
//! statements and the ops that hold branches / conditions.

#![allow(non_snake_case)]
#![allow(non_camel_case_types)]

use libperl_rs::{
    opcode, perl_hook, xs_boot, xs_sub, CvOrigin, CvWalker, Op, Perl, PpHook, IV, OP,
};

#[derive(Default)]
struct Counts {
    cvs: IV,
    wanted: IV,
    ops: IV,
    statements: IV,
    decisions: IV,
}

fn walk(op: Op, c: &mut Counts) {
    c.ops += 1;
    match op.opcode() {
        Some(opcode::OP_NEXTSTATE | opcode::OP_DBSTATE) => c.statements += 1,
        Some(
            opcode::OP_AND
            | opcode::OP_OR
            | opcode::OP_DOR
            | opcode::OP_XOR
            | opcode::OP_COND_EXPR
            | opcode::OP_ANDASSIGN
            | opcode::OP_ORASSIGN
            | opcode::OP_DORASSIGN,
        ) => c.decisions += 1,
        _ => {}
    }
    for kid in op.kids() {
        walk(kid, c);
    }
}

/// Returns (CVs seen, CVs in wanted files, ops walked, statements,
/// branch/condition ops). Covers the main program, phase blocks,
/// named subs and nested anonymous subs (libperl-rs GH-31 CvWalker).
#[xs_sub]
fn scan(my_perl: &Perl, prefix: &str) -> Vec<IV> {
    let mut c = Counts::default();
    let prefix = prefix.as_bytes();
    let mut walker = CvWalker::new(my_perl);
    walker.walk(&mut |cv, origin| {
        c.cvs += 1;
        let root = match origin {
            CvOrigin::Main => my_perl.main_root(),
            _ => cv.root_op(),
        };
        let Some(root) = root else { return };
        let wanted = cv
            .first_cop(my_perl)
            .or_else(|| {
                // main program: first COP under PL_main_root
                let mut stack = vec![root];
                while let Some(op) = stack.pop() {
                    if let Some(cop) = op.as_cop(my_perl) {
                        return Some(cop);
                    }
                    stack.extend(op.kids());
                }
                None
            })
            .and_then(|cop| cop.file_cstr().map(|f| f.to_bytes().starts_with(prefix)))
            .unwrap_or(false);
        if !wanted {
            return;
        }
        c.wanted += 1;
        walk(root, &mut c);
    });
    vec![c.cvs, c.wanted, c.ops, c.statements, c.decisions]
}

// ---------------------------------------------------------------
// Runtime collection lower bound: hook pp_nextstate and count each
// statement in an open-addressing table keyed by op address, with the
// same slab-reuse guards (op_next, CopFILE pointer) and the same
// "same file pointer as last time" fast path that Devel::Cover uses.

use std::os::raw::c_char;

#[derive(Clone, Copy)]
struct Slot {
    addr: *const OP,
    op_next: *const OP,
    file: *const c_char,
    count: u64,
}

const EMPTY: Slot = Slot {
    addr: std::ptr::null(),
    op_next: std::ptr::null(),
    file: std::ptr::null(),
    count: 0,
};

struct State {
    slots: Vec<Slot>,
    used: usize,
    last_file: *const c_char,
    last_wanted: bool,
    prefix: Vec<u8>,
    flushed: u64,
}

static mut STATE: Option<State> = None;

#[cold]
fn file_wanted(st: &State, file: *const c_char) -> bool {
    if file.is_null() {
        return false;
    }
    let f = unsafe { std::ffi::CStr::from_ptr(file) }.to_bytes();
    f.starts_with(&st.prefix)
}

#[cold]
fn grow(st: &mut State) {
    let old = std::mem::replace(&mut st.slots, vec![EMPTY; 0]);
    st.slots = vec![EMPTY; old.len() * 2];
    let mask = st.slots.len() - 1;
    for s in old.into_iter().filter(|s| !s.addr.is_null()) {
        let mut i = (s.addr as usize >> 4) & mask;
        while !st.slots[i].addr.is_null() {
            i = (i + 1) & mask;
        }
        st.slots[i] = s;
    }
}

static NEXTSTATE: PpHook = PpHook::new();

#[perl_hook]
fn rs_nextstate(perl: &Perl) -> *mut OP {
    unsafe {
        #[allow(static_mut_refs)]
        let st = STATE.as_mut().unwrap_unchecked();
        let cur = perl.current_op().unwrap_unchecked();
        let op = cur.as_ptr() as *const OP;
        let file = libperl_rs::Cop::from_raw_unchecked(op as *const _).file_ptr();
        if file != st.last_file {
            st.last_wanted = file_wanted(st, file);
            st.last_file = file;
        }
        if st.last_wanted {
            let mask = st.slots.len() - 1;
            let mut i = (op as usize >> 4) & mask;
            loop {
                let s = st.slots.get_unchecked_mut(i);
                if s.addr == op {
                    if s.op_next == (*op).op_next as *const OP && s.file == file {
                        s.count += 1;
                    } else {
                        // slab reuse: a different statement now lives here
                        st.flushed += s.count;
                        s.op_next = (*op).op_next;
                        s.file = file;
                        s.count = 1;
                    }
                    break;
                }
                if s.addr.is_null() {
                    *s = Slot { addr: op, op_next: (*op).op_next, file, count: 1 };
                    st.used += 1;
                    if st.used * 2 > st.slots.len() {
                        grow(st);
                    }
                    break;
                }
                i = (i + 1) & mask;
            }
        }
        NEXTSTATE.call_original(perl)
    }
}

/// Start counting statements in files whose name starts with `prefix`.
#[xs_sub]
fn install(my_perl: &Perl, prefix: &str) {
    unsafe {
        #[allow(static_mut_refs)]
        if STATE.is_some() {
            return;
        }
        STATE = Some(State {
            slots: vec![EMPTY; 1024],
            used: 0,
            last_file: std::ptr::null(),
            last_wanted: false,
            prefix: prefix.as_bytes().to_vec(),
            flushed: 0,
        });
        NEXTSTATE.install(my_perl, opcode::OP_NEXTSTATE, rs_nextstate);
    }
}

/// Returns (distinct statements seen, total executions counted).
#[xs_sub]
fn totals() -> Vec<IV> {
    unsafe {
        #[allow(static_mut_refs)]
        match STATE.as_ref() {
            None => vec![0, 0],
            Some(st) => vec![
                st.used as IV,
                (st.flushed + st.slots.iter().map(|s| s.count).sum::<u64>()) as IV,
            ],
        }
    }
}

xs_boot! {
    package = "CoverProto";
    subs = [scan, install, totals];
}
