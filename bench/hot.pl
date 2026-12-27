use strict; use warnings;
sub fib { my $n = shift; return $n < 2 ? $n : fib($n-1) + fib($n-2) }
my $s = 0;
for my $i (1..2_000_000) { if ($i % 3 == 0 || $i % 5 == 0) { $s += $i } else { $s -= 1 } }
print fib(25), " $s\n";
