package LibPerlRs::Cover;

# Deliberately no "use strict" / "use warnings" and no other module:
# everything loaded here is paid for by every test process.

our $VERSION = '0.01';

require XSLoader;
XSLoader::load(__PACKAGE__, $VERSION);

my $Started;
my @Pod;  # what followed "pod-" in "-coverage pod-also_private-xx"

sub import {
    my $class = shift;
    return if $Started++;

    my $env = defined $ENV{LIBPERLRS_COVER_OPTIONS} ? $ENV{LIBPERLRS_COVER_OPTIONS}
            : defined $ENV{DEVEL_COVER_OPTIONS}     ? $ENV{DEVEL_COVER_OPTIONS}
            :                                         "";
    my @o = (@_, split /,/, $env);

    my ($db, $silent, $blib) = ("cover_db", 0, -d "blib" ? 1 : 0);
    my $default_inc = 1;
    my (@inc, @unsupported);
    # branch and condition by default; "-coverage statement,subroutine"
    # leaves them out, and with them the hooks on the logical ops.
    my $decisions = 1;
    # Time by statement costs a clock reading per statement: only
    # when asked for ("-coverage time", or "all").
    my $timed = 0;
    # Pod coverage needs Pod::Coverage: only when asked for ("-coverage
    # pod", or "all" when Pod::Coverage is installed). 2: by name.
    my $pod = 0;
    while (@o) {
        local $_ = shift @o;
        /^-silent/ && do { $silent = shift @o; next };
        /^-db/     && do { $db     = shift @o; next };
        /^-blib/   && do { $blib   = shift @o; next };
        /^-merge/  && do { push @unsupported, "-merge 0" unless shift @o; next };
        /^-summary/ && do { shift @o; next };
        /^-coverage/ && do {
            my %c;
            while (@o && $o[0] !~ /^[-+]/) {
                my ($c, @opts) = split /-/, shift @o;
                next unless defined $c && length $c;
                $c{$c} = 1;
                @Pod = @opts if $c eq "pod";
                push @unsupported, "-coverage $c"
                    unless $c =~ /^(?:statement|subroutine|branch|condition|pod|time|all|default)$/;
            }
            $decisions = $c{branch} || $c{condition} || $c{all} || $c{default} ? 1 : 0;
            $timed     = $c{time} || $c{all} ? 1 : 0;
            $pod       = $c{pod} ? 2 : $c{all} ? 1 : 0;
            next;
        };
        /^([-+])inc/ && do {
            $default_inc = 0 if $1 eq "-";
            push @inc, shift @o while @o && $o[0] !~ /^[-+]/;
            next;
        };
        push @unsupported, $_;
        shift @o while @o && $o[0] !~ /^[-+]/;
    }
    warn __PACKAGE__ . ": not supported yet, ignored: @unsupported\n"
        if @unsupported && !$silent;

    push @inc, grep !ref, @INC if $default_inc;

    # The same choice Devel::Cover::DB::IO makes, without loading
    # anything: Sereal when both halves are installed, else JSON.
    my $has = sub {
        my $f = shift;
        for (@INC) { return 1 if !ref && -e "$_/$f" }
        0;
    };
    if ($pod && !$has->("Pod/Coverage.pm")) {
        warn __PACKAGE__ . ": Pod coverage is unavailable.  "
            . "Please install Pod::Coverage from CPAN.\n" if $pod > 1 && !$silent;
        $pod = 0;
    }

    my $format = $ENV{DEVEL_COVER_DB_FORMAT};
    unless ($format) {
        $format = $has->("Sereal/Decoder.pm") && $has->("Sereal/Encoder.pm")
            ? "Sereal" : "JSON";
    }

    # Like Devel::Cover: no block-scope optimisation (every statement
    # keeps its nextstate) and evals named "(eval N)[file:line]".
    $^P |= 0x004 | 0x100;

    my $err = _start($db, $format, join("\n", @inc), $blib ? 1 : 0, $decisions, $timed, $pod, join("-", @Pod),
                     $0, $^O, sprintf("%vd", $^V));
    die __PACKAGE__ . ": $err\n" if length $err;
}

# This module is loaded first, so its INIT block runs first and its
# END block runs last.
INIT { _snapshot() if $Started }

END { _finish() if $Started }

# Write the database. The XS side does it alone unless it meets subs
# the database does not describe yet: their branches and conditions
# are worded by B::Deparse (see LibPerlRs::Cover::Deparse) and
# Pod::Coverage says whether they are documented (see
# LibPerlRs::Cover::Pod), both loaded for that only.
sub _finish {
    local ($@, $!, $?);
    my $r = _report("");
    for (1 .. 5) {
        last unless $r =~ s/^\?\n?//;
        _pause(1);
        print STDERR __PACKAGE__, ": describing ", scalar(() = $r =~ /^[ms]\t/mg), " subs for $0\n"
            if $ENV{LIBPERLRS_COVER_TIMING};
        my $d = eval {
            my @d;
            if ($r =~ /^[ms]\t\d+\t\d+\td/m) {
                require LibPerlRs::Cover::Deparse;
                push @d, LibPerlRs::Cover::Deparse::describe($r);
            }
            if ($r =~ /^[ms]\t\d+\t\d+\td?p/m) {
                require LibPerlRs::Cover::Pod;
                push @d, LibPerlRs::Cover::Pod::describe($r, @Pod);
            }
            join "\n", @d;
        };
        my $err = $@;
        _pause(0);
        unless (defined $d) {
            $r = "can't describe the code: $err";
            last;
        }
        $r = _report($d);
    }
    $r = "can't settle the structure of the code" if $r =~ /^\?/;
    print STDERR __PACKAGE__ . ": $r\n" if length $r;
}

1;
__END__

=head1 NAME

LibPerlRs::Cover - experiment: Devel::Cover-compatible coverage collection in Rust

=head1 SYNOPSIS

  perl -MLibPerlRs::Cover script.pl
  HARNESS_PERL_SWITCHES=-MLibPerlRs::Cover prove -l t
  cover

=head1 DESCRIPTION

Collects statement, subroutine, branch and condition coverage (and,
when asked with C<-coverage>, pod and time) and writes it as a
Devel::Cover 1.52 database, so that Devel::Cover's C<cover> command
reports on it. An experiment; see the README next to this
distribution.

=cut
