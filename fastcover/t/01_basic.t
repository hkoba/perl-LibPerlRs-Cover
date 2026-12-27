use strict;
use warnings;
use Test::More;
use File::Temp qw(tempdir);
use JSON::PP ();

# Run a small program under LibPerlRs::Cover and read the database it
# writes (as JSON, which core perl can read).

my $dir = tempdir(CLEANUP => 1);

sub spew {
    my ($name, $text) = @_;
    open my $fh, ">", "$dir/$name" or die "$dir/$name: $!";
    print $fh $text;
    close $fh or die $!;
}

spew("Foo.pm", <<'EOF');
package Foo;
sub new { bless {}, shift }
sub twice {
    my ($self, $n) = @_;
    return $n * 2;
}
sub never { 1 }
1;
EOF

spew("main.pl", <<'EOF');
use lib ".";
use Foo;
my $o = Foo->new;
$o->twice($_) for 1 .. 3;
my ($a, $b);
my $c;
if ($o) { $c = 1 }
elsif ($a) { $c = 2 }
EOF

my @inc = map { ("-I", $_) } grep !ref, @INC;
sub run_once {
    local $ENV{DEVEL_COVER_DB_FORMAT} = "JSON";
    local $ENV{HARNESS_PERL_SWITCHES};
    local $ENV{PERL5OPT};
    my $pid = fork // die "fork: $!";
    unless ($pid) {
        chdir $dir or die "chdir: $!";
        exec $^X, @inc, "-MLibPerlRs::Cover=-db,cover_db", "main.pl";
        die "exec: $!";
    }
    waitpid $pid, 0;
    is $?, 0, "the program ran";
}

sub slurp_json {
    my $file = shift;
    open my $fh, "<", $file or die "$file: $!";
    local $/;
    JSON::PP->new->decode(<$fh>);
}

# What a run says about a file: line => [counts], by criterion.
sub by_line {
    my ($run, $file) = @_;
    my $digest    = $run->{digests}{$file} or return {};
    my $structure = slurp_json("$dir/cover_db/structure/$digest");
    is $structure->{file}, $file, "structure of $file";
    my %r;
    my $s = $run->{count}{$file}{statement};
    push @{ $r{statement}{ $structure->{statement}[$_] } }, $s->[$_] for 0 .. $#$s;
    my $c = $run->{count}{$file}{subroutine} || [];
    $r{subroutine}{ $structure->{subroutine}[$_][1] } = $c->[$_] for 0 .. $#$c;
    \%r;
}

sub runs {
    my @files = sort glob "$dir/cover_db/runs/*/cover.14";
    map { values %{ slurp_json($_)->{runs} } } @files;
}

run_once();
my ($run) = runs();
is_deeply $run->{collected}, [qw(statement subroutine)], "collected";

my $foo = by_line($run, "Foo.pm");
is_deeply $foo->{statement},
    { 2 => [1], 4 => [3], 5 => [3], 7 => [0] },
    "statements of Foo.pm";
is_deeply $foo->{subroutine}, { new => 1, twice => 3, never => 0 }, "subs of Foo.pm";

my $main = by_line($run, "main.pl");
is_deeply $main->{statement},
    {
        1 => [1, 1, 1], 2 => [1, 1, 1],   # use = BEGIN { require; import }
        3 => [1], 4 => [1],
        5 => [1], 6 => [1],               # run by one padrange op
        7 => [1, 1],
        8 => [0],                         # the elsif condition is no statement
    },
    "statements of main.pl";

# A second process finds its statements where the first one put them.
run_once();
my @runs = runs();
is scalar @runs, 2, "two runs";
is_deeply [map by_line($_, "Foo.pm")->{statement}, @runs],
    [($foo->{statement}) x 2], "both runs agree on Foo.pm";

done_testing;
