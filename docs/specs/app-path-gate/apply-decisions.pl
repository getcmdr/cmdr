#!/usr/bin/perl
# Applies a `waveN-decisions.tsv` to the tree, row by row, in order (run from the repo root):
#   perl docs/specs/app-path-gate/apply-decisions.pl docs/specs/app-path-gate/wave2-decisions.tsv
# Each row replaces its exact `before` text with `after` (both unescaped: \n, \t, \\). The
# `occurrences` column (default 1) is how many times `before` must stand in the file when the
# row applies; every one is replaced. A count that doesn't match fails the row loudly and
# changes nothing: that row is a bounce. `WAIT-*` rows are skipped.
use strict;
use warnings;

sub unescape {
    my ($s) = @_;
    $s =~ s/\\(\\|n|t)/$1 eq 'n' ? "\n" : $1 eq 't' ? "\t" : "\\"/ge;
    return $s;
}

my $failed = 0;
my $applied = 0;
my $file = shift @ARGV or die "usage: $0 <decisions.tsv>\n";
open my $tsv, '<', $file or die "$file: $!";
my $header = <$tsv>;
while (my $line = <$tsv>) {
    chomp $line;
    next if $line eq '';
    my @c = split /\t/, $line, -1;
    my ($crate, $path, $at, $class, $before, $after) = @c[0 .. 5];
    my $want = (defined $c[9] && $c[9] ne '') ? $c[9] : 1;
    next if $class =~ /^WAIT/;
    $before = unescape($before);
    $after  = unescape($after);
    open my $fh, '<', $path or die "$path: $!";
    local $/;
    my $s = <$fh>;
    close $fh;
    my ($n, $pos) = (0, 0);
    while ((my $i = index($s, $before, $pos)) >= 0) { $n++; $pos = $i + length $before; }
    if ($n != $want) {
        print STDERR "BOUNCE $path:$at ($class): `before` stands $n times, the row says $want\n";
        $failed++;
        next;
    }
    my $out = '';
    $pos = 0;
    while ((my $i = index($s, $before, $pos)) >= 0) {
        $out .= substr($s, $pos, $i - $pos) . $after;
        $pos = $i + length $before;
    }
    $out .= substr($s, $pos);
    open my $wh, '>', $path or die "$path: $!";
    print $wh $out;
    close $wh;
    $applied++;
}
print "applied $applied rows, $failed bounced\n";
exit($failed ? 1 : 0);
