package Mark; use Time::HiRes ();
my $t0 = $ENV{MARK_T0}; 
printf STDERR "MARK loaded %.3f\n", Time::HiRes::time() - $t0;
INIT { printf STDERR "MARK init %.3f\n", Time::HiRes::time() - $t0 }
END { printf STDERR "MARK end %.3f\n", Time::HiRes::time() - $t0 }
1;
