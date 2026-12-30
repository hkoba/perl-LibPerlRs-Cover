#!/usr/bin/tclsh
# publish.tcl -- release procedure of the LibPerlRs-Cover CPAN distribution
# (modeled on perl-LibPerlRs-Inspect/publish.tcl)
#
# usage: ./publish.tcl [-n] [-step '1 2 ...'] [-yes]
#
#   -n          dry run: print the commands instead of running them. The
#               read-only checks (git state, versions, MANIFEST) still run.
#   -step LIST  run only these steps. Steps 1-5 touch nothing outside this
#               directory, so `./publish.tcl -step '1 2 3 4 5'` is a full
#               rehearsal; step 6 uploads and step 7 tags and pushes.
#               Step 0 edits files and commits: see below.
#
# The version is bumped by hand, in one place. Before the release:
#   - set $VERSION in lib/LibPerlRs/Cover.pm
#     (a developer release has an underscore: 0.01_01; the stable release
#     after 0.01_01 is 0.02, since 0.01_01 sorts above 0.01)
#   - put that version at the top of Changes, with what changed
#     (the date may be left out: "0.03" alone on the line)
# and run this script, with these two files not committed, or committed.
# Step 0 then
#   - stops if the tag of that version exists (bump the version),
#   - gives the other modules, those under lib/LibPerlRs/Cover/, the
#     version of Cover.pm,
#   - puts today's date on the first entry of Changes if it has none,
#   - commits these files as "Bump LibPerlRs-Cover to <version>".
# It stops, before it edits, if any other file has changes that are
# not committed. When there is nothing to change it does nothing, so
# a run that failed in a later step can be run again.
#
# What is specific to this distribution:
#
# 1. MANIFEST is maintained by hand (`make manifest`). A dist built from
#    a stale one lacks sources and cannot compile, so STEP 3 fails on
#    any difference between MANIFEST and the tree.
# 2. The real build is cargo. STEP 4 (`make disttest`) builds the unpacked
#    dist from scratch, which is what proves the tarball is complete.
# 3. kwalitee (STEP 5) honors the MANIFEST.SKIP shipped in the dist: a
#    pattern there that matches META.yml / META.json makes it report them
#    as missing.
# 4. The upload (STEP 6) is `cpan-upload`, which reads ~/.pause (it may be
#    gpg-encrypted). A PAUSE file name can never be reused, even after the
#    file is deleted: a failed release needs a new version.
# 5. Makefile.PL writes no Makefile for a perl it cannot build with (no
#    cargo, for one). The perl is the one in PATH, or $PERL:
#    `PERL=/usr/bin/perl ./publish.tcl`. STEPs 4 and 5 remove the old
#    Makefile first, so that a refusal is not hidden by a stale one.

#----------------------------------------
# my librun
package require cmdline

proc RUN args {
    puts "# $args"
    if {$::opts(n)} return
    # Send the output to stdout unless a redirection is given (only at the end)
    if {[lindex $args end-1] ni {">" ">@" ">>"}} {
        lappend args >@ stdout
    }
    =RUN {*}$args
}

proc =RUN args {
    exec -ignorestderr {*}$args 2>@ stderr
}

# Use ** to make a Tcl command itself subject to the dry run
proc ** args {
    puts "# $args"
    if {$::opts(n)} return
    {*}$args
}
#----------------------------------------

proc readModuleVersion {pmFn} {
    =RUN $::perl -nle {
        /^our \$VERSION = '([^']+)';/ and print $1 and ++$ok and last;
        END {exit 1 if not $ok}
    } $pmFn
}

# The version of the first entry of Changes
proc readChangesVersion {fn} {
    =RUN $::perl -nle {
        /^(\d\S*)(?:\s|$)/ and print $1 and ++$ok and last;
        END {exit 1 if not $ok}
    } $fn
}

proc confirm {msg} {
    if {$::opts(yes) || $::opts(n)} { return 1 }
    puts -nonewline "$msg \[y/N] "
    flush stdout
    if {[gets stdin ans] < 0} { return 0 }
    string match -nocase y* [string trim $ans]
}

#----------------------------------------

array set ::opts [cmdline::getoptions ::argv {
    {n "dry-run"}
    {step.arg "" "Run only specific steps"}
    {yes "skip the confirmation prompt before the upload"}
}]

proc STEP {n message command} {
    if {$::opts(step) ne "" && $n ni $::opts(step)} return
    puts "# ($n) $message"
    if {[catch {uplevel #0 $command} err]} {
        puts stderr "ERROR in step $n: $err"
        exit 1
    }
}

#----------------------------------------

cd [file dirname [file normalize [info script]]]

set ::perl       [expr {[info exists ::env(PERL)] ? $::env(PERL) : "perl"}]
set ::distName   LibPerlRs-Cover
set ::version    [readModuleVersion lib/LibPerlRs/Cover.pm]
set ::tag        v$::version
# The modules that take their version from Cover.pm
set ::otherModules [lsort [glob lib/LibPerlRs/Cover/*.pm]]
set ::tarball    $::distName-$::version.tar.gz
set ::isDev      [string match *_* $::version]
set ::lastTag    [=RUN git tag -l v* --sort=-v:refname | head -1]

puts "# $::distName $::version ([expr {$::isDev ? {developer release} : {stable release}}],\
 previous tag: [expr {$::lastTag eq {} ? {none} : $::lastTag}])"

# The first entry of Changes: {line-number version rest-of-line}
proc readChangesEntry {fn} {
    set fh [open $fn]
    set lines [split [read $fh] \n]
    close $fh
    set i 0
    foreach line $lines {
        if {[regexp {^(\d\S*)(.*)$} $line -> version rest]} {
            return [list $i $version $rest]
        }
        incr i
    }
    error "$fn has no entry"
}

proc setChangesDate {fn lineNo version date} {
    set fh [open $fn]
    set lines [split [read $fh] \n]
    close $fh
    lset lines $lineNo "$version\t$date"
    set fh [open $fn w]
    puts -nonewline $fh [join $lines \n]
    close $fh
}

# Set in a dry run when step 0 has something to change: steps 1 and 2
# would fail on what step 0 did not do.
set ::dryPending 0

STEP 0 "bump (tag is new / the other modules / date in Changes / commit)" {
    if {[=RUN git branch --show-current] ne "main"} {
        error "not on the main branch"
    }
    RUN git fetch --tags origin
    if {[=RUN git rev-list --count "HEAD..@{u}"] != 0} {
        error "main is behind its upstream: git pull first"
    }
    if {[=RUN git tag -l $::tag] ne ""} {
        error "tag $::tag exists already: bump \$VERSION in\
 lib/LibPerlRs/Cover.pm by hand (a PAUSE file name cannot be reused)"
    }

    # Only these go into the commit. Any other change stops the run
    # before a file is edited.
    set bumpFiles [list lib/LibPerlRs/Cover.pm {*}$::otherModules Changes]
    set dirty {}
    foreach line [split [=RUN git status --porcelain --untracked-files=no] \n] {
        if {$line eq ""} continue
        set fn [string range $line 3 end]
        if {$fn ni $bumpFiles} {
            error "$fn has changes that are not committed (commit it first)"
        }
        lappend dirty $fn
    }

    lassign [readChangesEntry Changes] lineNo changesVersion rest
    if {$changesVersion ne $::version} {
        error "the first entry of Changes is $changesVersion, not $::version:\
 write the entry of $::version"
    }
    set hasDate [regexp {^\s+\d{4}-\d\d-\d\d\M} $rest]
    if {!$hasDate && [string trim $rest] ne ""} {
        error "the first entry of Changes has \"[string trim $rest]\"\
 after the version, which is not a date (yyyy-mm-dd)"
    }

    foreach pm $::otherModules {
        set v [readModuleVersion $pm]
        if {$v eq $::version} continue
        puts "# $pm: $v -> $::version"
        # Only the first "our $VERSION = '...';" line, the one that
        # readModuleVersion reads.
        RUN $::perl -pi -e {
            BEGIN { $new = shift }
            !$done and s/^our \$VERSION = '[^']+';/our \$VERSION = '$new';/ and $done = 1;
        } $::version $pm
        if {$pm ni $dirty} { lappend dirty $pm }
    }

    if {!$hasDate} {
        set today [clock format [clock seconds] -format %Y-%m-%d]
        puts "# Changes: $::version gets the date $today"
        ** setChangesDate Changes $lineNo $::version $today
        if {"Changes" ni $dirty} { lappend dirty Changes }
    }

    if {$dirty eq ""} {
        puts "# nothing to change"
    } else {
        RUN git add -- {*}$dirty
        RUN git commit -m "Bump $::distName to $::version" -- {*}$dirty
        if {$::opts(n)} { set ::dryPending 1 }
    }
}

STEP 1 "preconditions (clean tree / main / up to date / tag is new)" {
    if {$::dryPending} {
        puts "# (dry run: the changes of step 0 are not committed)"
    } elseif {[=RUN git status --porcelain --untracked-files=no] ne ""} {
        error "the working tree is not clean (commit first)"
    }
    if {[=RUN git branch --show-current] ne "main"} {
        error "not on the main branch"
    }

    RUN git pull --ff-only

    if {[=RUN git tag -l $::tag] ne ""} {
        error "tag $::tag exists already: bump the version\
 (a PAUSE file name cannot be reused)"
    }
}

STEP 2 "version consistency (Cover.pm / the other modules / Changes)" {
    if {$::dryPending} {
        puts "# (dry run: step 0 would set these)"
    } else {
        foreach pm $::otherModules {
            set v [readModuleVersion $pm]
            if {$v ne $::version} {
                error "$pm has version $v,\
 lib/LibPerlRs/Cover.pm has $::version (step 0 sets it)"
            }
        }
        set changesVersion [readChangesVersion Changes]
        if {$changesVersion ne $::version} {
            error "the first entry of Changes is $changesVersion, not $::version"
        }
        if {![regexp {^\s+\d{4}-\d\d-\d\d\M} [lindex [readChangesEntry Changes] 2]]} {
            error "the first entry of Changes has no date (yyyy-mm-dd)"
        }
        puts "# version $::version OK"
    }
}

STEP 3 "MANIFEST matches the tree" {
    # `make distcheck` only prints the differences; fail on them here.
    # Read-only, so it runs in a dry run too.
    =RUN $::perl -MExtUtils::Manifest=fullcheck -e {
        my ($missing, $extra) = fullcheck();
        exit 1 if @$missing or @$extra;
    } >@ stdout
    puts "# MANIFEST OK"
}

STEP 4 "build and test the unpacked dist (make disttest)" {
    ** file delete Makefile
    RUN $::perl Makefile.PL
    RUN make disttest
}

STEP 5 "make the tarball and inspect it (contents / kwalitee)" {
    ** file delete $::tarball
    ** file delete Makefile
    RUN $::perl Makefile.PL
    RUN make dist

    if {![file exists $::tarball]} {
        if {!$::opts(n)} {
            error "$::tarball was not created"
        }
        puts "# (dry run: no tarball to inspect)"
    } else {
        set files {}
        foreach f [split [=RUN tar tzf $::tarball] \n] {
            lappend files [regsub "^$::distName-$::version/" $f {}]
        }

        # Needed by the build on the user's side, or by PAUSE / MetaCPAN
        foreach need {
            Makefile.PL MANIFEST META.json META.yml
            Changes LICENSE README.md
            Cargo.toml Cargo.lock build.rs
            src/lib.rs src/out.rs builder/cargo-build.pl
            lib/LibPerlRs/Cover.pm lib/LibPerlRs/Cover/Deparse.pm
            lib/LibPerlRs/Cover/Ignore.pm lib/LibPerlRs/Cover/Pod.pm t/01_basic.t
        } {
            if {$need ni $files} {
                error "$::tarball lacks $need"
            }
        }

        # Development-only files
        foreach f $files {
            foreach banned {
                publish.tcl .releaserc .gitignore MANIFEST.SKIP
                tools/* bench/* target/* blib/* local/* .github/* .claude/*
            } {
                if {[string match $banned $f]} {
                    error "$::tarball contains $f (check MANIFEST.SKIP)"
                }
            }
        }
        puts "# $::tarball contents OK ([llength $files] entries)"

        if {[auto_execok cpants_lint.pl] eq ""} {
            puts "# cpants_lint.pl is not installed: kwalitee check skipped\
 (cpanm App::CPANTS::Lint)"
        } else {
            set report [=RUN cpants_lint.pl $::tarball]
            puts $report
            if {[string match "*Failed core Kwalitee*" $report]} {
                error "core kwalitee metrics failed"
            }
        }
    }
}

STEP 6 "upload to PAUSE (cpan-upload)" {
    if {![file exists $::tarball] && !$::opts(n)} {
        error "$::tarball does not exist (run step 5 first)"
    }
    if {![confirm "Upload $::tarball to PAUSE\
 ([expr {$::isDev ? {developer release, not indexed} : {STABLE release}}])?"]} {
        error "aborted"
    }
    RUN cpan-upload $::tarball
}

STEP 7 "afterwards (tag + push)" {
    RUN git tag -a $::tag -m "Release $::version"
    RUN git push
    RUN git push origin $::tag

    puts "# Next, by hand:"
    puts "#   - wait for the PAUSE mails (upload received; indexer report for a stable release)"
    puts "#   - watch the CPAN Testers results: NA where cargo / libclang is missing"
    puts "#     or the OS is not Linux is expected, FAIL is not"
    if {$::isDev} {
        puts "#   - the stable release after $::version must sort above it (e.g. 0.01_01 -> 0.02)"
    }
}
