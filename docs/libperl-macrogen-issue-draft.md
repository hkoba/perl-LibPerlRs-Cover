Title: CopSTASHPV / PmopSTASHPV are suppressed on perl 5.26–5.30 by auto-generated skip_codegen patches

## Symptom

While working on hkoba/libperl-rs#31 I added `Cop::stash_name_cstr()` on top of `libperl_sys::thx::CopSTASHPV`. It builds on 5.20, 5.32–5.42 and fails on `perl:5.30-threaded`:

```
error[E0425]: cannot find function, tuple struct or tuple variant `CopSTASHPV` in module `libperl_sys::thx`
```

The generated `macro_bindings.rs` for 5.30 has:

```
// [CODEGEN_SUPPRESSED] CopSTASHPV [THX] - macro function (apidoc patch)
// Reason: type-check fails on perl 5.30 (auto-generated)
...
// [CODEGEN_SUPPRESSED] PmopSTASHPV [THX] - macro function (apidoc patch)
```

## Where it comes from

`apidoc/v5.26.patches.json`, `v5.28.patches.json` and `v5.30.patches.json` each carry a `skip_codegen` entry for `CopSTASHPV` and `PmopSTASHPV`, with the reason "type-check fails on perl 5.NN (auto-generated)" (output of `tools/build-error-to-vpatches.pl`).

The neighbouring versions generate both functions (libperl-macrogen 0.1.12, apidoc data 1.15):

| perl | CopSTASHPV |
|---|---|
| 5.20 threaded / non-threaded | generated |
| 5.22, 5.24 | no patch entry (not built here) |
| 5.26, 5.28 | suppressed by patch (not built here) |
| 5.30 threaded | suppressed by patch |
| 5.32 threaded | generated |
| 5.36 threaded | generated |
| 5.42 threaded / non-threaded | generated |

What 5.20 threaded generates, for reference:

```rust
pub unsafe fn CopSTASHPV(my_perl: *mut PerlInterpreter, c: *const COP) -> *mut c_char {
    unsafe {
        if ! CopSTASH (my_perl , c) . is_null () { HvNAME_get (CopSTASH (my_perl , c) as * const SV) } else { std :: ptr :: null_mut () }
    }
}
```

On 5.30 threaded the pieces this body needs are all generated, with the same signatures as on 5.20:

```rust
pub unsafe fn CopSTASH(my_perl: *mut PerlInterpreter, c: *const COP) -> *mut HV
pub unsafe fn HvNAME_get(hv: *const SV) -> *mut c_char
pub unsafe fn HvNAME(hv: *const HV) -> *mut c_char
```

So the 5.20 body would type-check as is on 5.30. I have not reproduced the original type error: that needs a 5.30 build with the two patch entries removed.

## Guess

The entries may be stale. They were recorded from a build failure at some earlier macrogen version, and commit 1e4bb69 ("5.28/5.30 の SvREFCNT_dec/Padlist 系 skip 6 件を実走再評価で解除") already lifted six other 5.28/5.30 skips that had stopped failing. `CopSTASHPV` / `PmopSTASHPV` may be in the same situation, for example if the failure was a missing `as *const SV` cast on the `HvNAME_get` argument that the generator now emits.

## Proposal

1. Remove the `CopSTASHPV` and `PmopSTASHPV` entries from the 5.26 / 5.28 / 5.30 patch files and rebuild on those versions (threaded and non-threaded).
2. If they build: drop the entries and bump the apidoc data version.
3. If they still fail: replace "auto-generated" with the actual error in `reason`, so the next reader can tell whether it is a generator bug or a real header difference.
4. More generally, the auto-generated skip lists have no way to notice that an entry stopped being needed. A periodic "build with all version-specific `skip_codegen` patches disabled, diff the failures against the lists" job would catch this class.

## Impact

Low. libperl-rs works around it with `CopSTASH` + `HvNAME`, which is generated everywhere. Filing so that the gap is recorded and the skip lists get a re-check.
