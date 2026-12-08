#!/usr/bin/perl
# Rewrites every `FileEntry::new(a, b, c, d)` in the given files to
# `FileEntry::test_row(a, b, c, d)`, dropping `.into()` inside the call
# (test_row takes `impl AsRef<str>`).
use strict;
use warnings;
for my $f (@ARGV) {
    open my $fh, '<', $f or die "$f: $!";
    local $/;
    my $s = <$fh>;
    close $fh;
    my $out = '';
    my $n   = 0;
    while ($s =~ /FileEntry::(?:new|test_row)\(/g) {
        my $start = $-[0];
        my $open  = $+[0];
        my $p     = $open;
        my $depth = 1;
        while ($depth > 0 && $p < length $s) {
            my $c = substr($s, $p, 1);
            $depth++ if $c eq '(';
            $depth-- if $c eq ')';
            $p++;
        }
        my $args = substr($s, $open, $p - $open - 1);
        $args =~ s/\.(?:into|to_string|to_owned)\(\)//g;
        $out .= substr($s, 0, $start) . "FileEntry::test_row($args)";
        $s = substr($s, $p);
        pos($s) = 0;
        $n++;
    }
    $out .= $s;
    if ($n) {
        open my $wh, '>', $f or die "$f: $!";
        print $wh $out;
        close $wh;
        print "$f: $n\n";
    }
}
