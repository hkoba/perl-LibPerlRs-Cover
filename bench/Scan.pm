package Scan; use Time::HiRes 'time'; use CoverProto;
# Runs in an END block, i.e. just before Devel::Cover's own report.
END {
  my $prefix = $ENV{SCAN_PREFIX} // "";
  my @best;
  for (1..5) { my $s = time; my @r = CoverProto::scan($prefix); my $e = time - $s; @best = ($e, @r) if !@best || $e < $best[0] }
  open my $fh, ">>", $ENV{WRAP_OUT};
  printf $fh "RUST scan(prefix=%s) %.6fs subs=%d wanted=%d ops=%d stmts=%d decisions=%d\n", $prefix, @best;
}
1;
