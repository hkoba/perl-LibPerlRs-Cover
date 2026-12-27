package Wrap;
use Time::HiRes 'time';
my (%t, %n);
no strict 'refs';
no warnings 'redefine';

sub dump {
  open my $fh, ">>", $ENV{WRAP_OUT} or return;
  printf $fh "WRAP %-40s %6d calls %.3fs\n", $_, $n{$_}, $t{$_} for sort keys %t;
}

for my $name (qw(
  Devel::Cover::_report Devel::Cover::check_files
  Devel::Cover::get_cover_progress Devel::Cover::_report_progress
  Devel::Cover::_write_coverage_db Devel::Cover::_filter_cover_files
  Devel::Cover::_seed_pad_cvs Devel::Cover::_seed_entered_subs
  Devel::Cover::use_file Devel::Cover::_write_file_level
  Devel::Cover::get_location Devel::Cover::add_statement_cover
  Devel::Cover::add_branch_cover Devel::Cover::add_condition_cover
  Devel::Cover::DB::Structure::set_file Devel::Cover::DB::write
  Devel::Cover::DB::Structure::write Devel::Cover::DB::Digests::write
  Devel::Cover::DB::Structure::store_counts
)) {
  defined &$name or next;
  my $orig = \&$name;
  *$name = sub {
    my $s = time;
    my @r = wantarray ? $orig->(@_) : scalar $orig->(@_);
    $t{$name} += time - $s;
    $n{$name}++;
    Wrap::dump() if $name eq "Devel::Cover::_report";
    wantarray ? @r : $r[0];
  };
}

my $inner = 0;
{
  my $orig = \&Devel::Cover::get_cover;
  *Devel::Cover::get_cover = sub {
    my $top = !$inner++;
    my $s   = time;
    my @r   = $orig->(@_);
    $inner--;
    if ($top) { $t{get_cover_top} += time - $s; $n{get_cover_top}++ }
    @r;
  };
}
1;
