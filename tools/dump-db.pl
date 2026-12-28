#!/usr/bin/perl
# Print what a cover_db says, one line per source line and criterion,
# in a form that two databases can be diffed by:
#
#   file <TAB> criterion <TAB> line <TAB> values...
#
# The values of one source line are sorted, so that the order in
# which two tools number the statements of a line does not matter.
# Uses Devel::Cover's own reader, i.e. what `cover` would report.
use strict;
use warnings;
use Devel::Cover::DB;

my $dir = shift or die "usage: $0 cover_db\n";
my $db  = Devel::Cover::DB->new(db => $dir);
$db = $db->merge_runs;
my $cover = $db->cover;

for my $file (sort $cover->items) {
    my $f = $cover->file($file);
    for my $criterion (sort $f->items) {
        next if $criterion eq "time";
        my $c = $f->criterion($criterion);
        for my $line (sort { $a <=> $b } $c->items) {
            my @v = map {
                my @x;
                if ($criterion eq "branch" || $criterion eq "condition") {
                    # every outcome, and what the report will print
                    @x = (join(",", map $_ // 0, @{ $_->[0] }), $_->text);
                    push @x, $_->type if $criterion eq "condition";
                    tr/\t\n/  / for @x;
                } else {
                    @x = ($_->covered);
                    push @x, $_->name if $_->can("name") && $criterion =~ /^(?:subroutine|pod)$/;
                }
                join ":", @x;
            } @{ $c->location($line) };
            print join("\t", $file, $criterion, $line, sort @v), "\n";
        }
    }
}
