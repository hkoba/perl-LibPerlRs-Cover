#!/bin/zsh
# Run every script of a corpus under Devel::Cover and under
# LibPerlRs::Cover and compare what the two databases say.
#
#   diff-corpus.zsh CORPUS_DIR WORK_DIR [script...]
#
# CORPUS_DIR holds the scripts in tests/ (a copy of Devel::Cover's
# own tests/ directory). Results go to WORK_DIR/<script>/.
emulate -L zsh

# The criteria both are run with; COVERAGE=statement,subroutine,branch,condition,pod
# adds pod.
coverage=${COVERAGE:-statement,subroutine,branch,condition}

here=${0:A:h}
blib=$here/../fastcover/blib
corpus=${1:?corpus dir}; work=${2:?work dir}; shift 2
mkdir -p $work
work=${work:A}
cd $corpus

scripts=($@)
if (( ! $#scripts )); then
  for f in tests/*; do
    [[ -f $f && $f:t != *.* ]] && scripts+=($f:t)
  done
fi

integer same=0 differ=0 failed=0
for s in $scripts; do
  d=$work/$s
  rm -rf $d; mkdir -p $d
  timeout 60 perl -MDevel::Cover=-db,$d/dc,-silent,1,-coverage,$coverage tests/$s \
    >$d/dc.out 2>$d/dc.err </dev/null
  dc_status=$?
  timeout 60 perl -Mblib=$blib -MLibPerlRs::Cover=-db,$d/rs,-silent,1,-coverage,$coverage tests/$s \
    >$d/rs.out 2>$d/rs.err </dev/null
  rs_status=$?
  perl $here/dump-db.pl $d/dc >$d/dc.dump 2>$d/dc.dump.err || true
  perl $here/dump-db.pl $d/rs >$d/rs.dump 2>$d/rs.dump.err || true
  if (( dc_status != rs_status )); then
    print "FAIL  $s (exit $dc_status vs $rs_status)"; failed+=1
  elif diff -u $d/dc.dump $d/rs.dump >$d/diff; then
    same+=1
  else
    print "DIFF  $s ($(grep -c '^[-+][^-+]' $d/diff) lines)"; differ+=1
  fi
done
print "same $same, differ $differ, failed $failed (of $#scripts)"
