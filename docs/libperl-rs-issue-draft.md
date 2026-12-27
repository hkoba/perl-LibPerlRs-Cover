Title: High-level API for coverage/profiler-style tools: pp hooks, complete CV enumeration, allocation-free COP accessors

## Background

I ran a feasibility experiment: can Devel::Cover be made faster by doing its work through libperl-rs? (perl 5.42.3 thread-multi, Devel::Cover 1.52 and its unreleased HEAD, libperl-rs 0.4.6.)

Short answer: yes, and the win is in the per-process fixed cost, not in op counting.

- Plack test suite (154 files): 22.8s plain, 102s under Devel::Cover HEAD. That is about 0.5s per test process.
- Of that 0.5s, 0.23s is `check_files` (two `B::walksymtable` passes over ~4900 CVs) and 0.04-0.08s is the B / B::Deparse optree walk. Loading B, B::Deparse and friends is another ~0.1s.
- A Rust XS sub built on `StashWalker` + `Op::kids()` does the equivalent enumeration and walk in 1.5 ms (55 wanted subs), or 9 ms for every loaded sub (2572 subs, 150k ops).
- A Rust `pp_nextstate` hook that counts statements costs about 4 ns per statement (0.266s -> 0.274s for 3.5M statements).

The prototype is not feature-equivalent to Devel::Cover (see gap 2), so read these as orders of magnitude.

`#[xs_sub]` / `xs_boot!` and `StashWalker` made the prototype about 150 lines. The gaps below are where I had to drop to raw `libperl_sys`, or where the high-level layer does not reach yet.

## Gaps found

### 1. No high-level way to hook a pp function

The runtime collector replaces `PL_ppaddr[OP_NEXTSTATE]` and chains to the original. Today that is all raw:

```rust
static mut STATE: Option<State> = None;   // holds `orig`

unsafe extern "C" fn rs_nextstate(my_perl: *mut PerlInterpreter) -> *mut OP {
    let st = STATE.as_mut().unwrap_unchecked();
    let op = (*my_perl).Iop as *const OP;          // should be PL_op!(my_perl)
    let file = CopFILE(op as *const COP);
    /* ... count ... */
    (st.orig)(my_perl)
}

let ix = libperl_sys::opcode::OP_NEXTSTATE as usize;
let orig = PL_ppaddr[ix].expect("pp_nextstate");
PL_ppaddr[ix] = Some(rs_nextstate);
```

Things the user has to get right by hand: the `pTHX` difference between threaded and non-threaded perls in the hook's signature, where to keep `orig`, `PL_op_mutex`, and that ops compiled before the swap keep the old `op_ppaddr`.

Proposal:

- A `#[pp_hook]`-style attribute (sibling of `#[xs_sub]`, built on `#[thx]`) that generates the correct `extern "C"` signature for both build modes and gives the body the current op as `Op` / `Cop`.
- `Perl::hook_ppaddr(opcode, hook) -> PpAddr` returning the previous function so the hook can chain. Takes `PL_op_mutex` on threaded builds.
- The same for `PL_check` (`wrap_op_checker`), so a tool can instead mark ops at compile time.
- Optionally `PL_runops` replacement, which is what Devel::Cover falls back to and what profilers use.

### 2. CV enumeration stops at named subs

`StashWalker` yields named subs only. In the experiment it found 146 statements where Devel::Cover reports 293 for the same test, because these are not reachable through it:

- anonymous subs and closures (reached through the pads of their outer CV)
- `BEGIN` / `UNITCHECK` / `CHECK` / `INIT` / `END` blocks (`PL_beginav` etc.)
- the main program (`PL_main_cv`, `PL_main_root`, `PL_main_start`)
- top-level code of `require`d files and string evals (only visible while they run)

Proposal:

- `Perl::main_cv()`, `Perl::main_root()`, `Perl::main_start()`.
- `Perl::special_blocks(Phase) -> impl Iterator<Item = Cv>` over the phase AVs.
- Pad *values*, not only names: `Cv::pad(depth)` / an iterator of CVs held in a pad, plus `Cv::outside()`, `Cv::is_anon()`, `Cv::depth()`. `pad.rs` currently exposes `PadNames` only.
- A walker that combines these ("every CV with a body that perl currently holds"), with the seen-set keyed by CV address.

### 3. COP accessors allocate

`Cop::file()` returns `Option<String>`. That is fine for reporting, but a hook runs per statement and wants to compare the `CopFILE` pointer with the previous one and never touch the bytes. `StashWalker` similarly builds a `String` for each package and name.

Proposal:

- `Cop::file_ptr() -> *const c_char` and `Cop::file_cstr() -> Option<&CStr>`.
- `Cop::stash_name()` in the same borrowed form.
- A borrowed variant of `SubEntry` (or a callback that receives `&[u8]` names) for callers that only want the `Cv`.

### 4. No way to learn that an op was freed

Counting by op address is only correct if slab reuse is detected. Devel::Cover and my prototype both guard with `(op_next, CopFILE pointer)` heuristics. Perl has `PL_opfreehook` for exactly this.

Proposal: `Perl::set_opfree_hook(hook) -> previous`, in the same style as item 1.

### 5. Minor

- Matching on `Op::name()` strings is the path of least resistance in a tree walk. A doc example that matches on `Op::opcode()` would steer users to the cheaper form.
- Building a loadable module needs the demo's hand-written Makefile (`lib<Name>.so` -> `blib/arch/auto/<Name>/<Name>.so`). A small helper in `libperl-config`, or a documented recipe for use from `Makefile.PL` / `Build.PL`, would remove the copy-paste.

## Suggested order

2 and 3 are plain additions to the newtype layer and unblock a correct END-phase scanner, which is where the measured win is. 1 and 4 need design (macro shape, both build modes) and can follow.

Happy to split this into separate issues.

## Verification path

The prototype crate (`CoverProto`: `scan`, `install`, `totals`) and the benchmark scripts are in my working tree for perl-LibPerlRs-Cover. Each item above can be checked by deleting the corresponding raw `libperl_sys` use from it, and item 2 by comparing statement counts against Devel::Cover's structure for the same run.
