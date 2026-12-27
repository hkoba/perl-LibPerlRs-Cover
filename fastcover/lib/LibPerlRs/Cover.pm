package LibPerlRs::Cover;

# Deliberately no "use strict" / "use warnings" and no other module:
# everything loaded here is paid for by every test process.

our $VERSION = '0.01';

require XSLoader;
XSLoader::load(__PACKAGE__, $VERSION);

my $Started;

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
    while (@o) {
        local $_ = shift @o;
        /^-silent/ && do { $silent = shift @o; next };
        /^-db/     && do { $db     = shift @o; next };
        /^-blib/   && do { $blib   = shift @o; next };
        /^-merge/  && do { push @unsupported, "-merge 0" unless shift @o; next };
        /^-summary/ && do { shift @o; next };
        /^-coverage/ && do {
            while (@o && $o[0] !~ /^[-+]/) {
                my $c = shift @o;
                push @unsupported, "-coverage $c"
                    unless $c eq "statement" || $c eq "subroutine";
            }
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
    my $format = $ENV{DEVEL_COVER_DB_FORMAT};
    unless ($format) {
        my $has = sub {
            my $f = shift;
            for (@INC) { return 1 if !ref && -e "$_/$f" }
            0;
        };
        $format = $has->("Sereal/Decoder.pm") && $has->("Sereal/Encoder.pm")
            ? "Sereal" : "JSON";
    }

    # Like Devel::Cover: no block-scope optimisation (every statement
    # keeps its nextstate) and evals named "(eval N)[file:line]".
    $^P |= 0x004 | 0x100;

    my $err = _start($db, $format, join("\n", @inc), $blib ? 1 : 0,
                     $0, $^O, sprintf("%vd", $^V));
    die __PACKAGE__ . ": $err\n" if length $err;
}

# This module is loaded first, so its INIT block runs first and its
# END block runs last.
INIT { _snapshot() if $Started }

END {
    if ($Started) {
        my $err = _report();
        print STDERR __PACKAGE__ . ": $err\n" if length $err;
    }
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

Collects statement and subroutine coverage and writes it as a
Devel::Cover 1.52 database, so that Devel::Cover's C<cover> command
reports on it. An experiment; see the README next to this
distribution.

=cut
