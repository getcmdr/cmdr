# The close's row classes, for `docs/specs/app-path-gate/cut-decisions.pl` (a hunk's
# `before` and `after` in, `(class, note)` out). The classes and their forms:
# `docs/specs/app-path-close.md` § "The forms". Run from the repo root:
#   perl docs/specs/app-path-gate/cut-decisions.pl <base> docs/specs/app-path-close/classes.pl <file>... > waveN-decisions.tsv
use strict;
use warnings;

our $classify = sub {
    my ($before, $after) = @_;
    my @rules = (
        [qr/patch_display_path|patch_(?:mutation|created|modified|deleted|renamed)_at|display_path_for/,
            'C1-seam-typed', 'the `std::path` twin of a typed seam goes; the typed form keeps the base name'],
        [qr/scan_(?:tree|one|trees|conflicts)_at|fold_batch_at|\bbridged\(/,
            'C1-seam-typed', 'the `std::path` twin of a typed seam goes; the typed form keeps the base name'],
        [qr/BridgedPath|app_root\(\)|app_root_path/,
            'C2-remote-root', '`RemoteRoot` holds its root as a listed app path plus the `std::path` text its std callers anchor'],
        [qr/root_echo/, 'C3-typed-arithmetic', 'the root echo reads its two spellings by app-path arithmetic, POSIX on every host'],
        [qr/volume_path_leads_to|create_directory\(dir\)|ancestor/,
            'C3-typed-arithmetic', '`create_directory_all` walks its ancestors by `parent()`, errors carry `wire()`'],
        [qr/canonicali[sz]e|app_verbatim|app_of|os_text|resolve_(?:links|spelled)/,
            'C4-fixture-door', 'the in-memory fixture reads a `std::path` argument at `from_native_row` and a link target as its text'],
        [qr/lane_key|LaneKey|SourceChanged/, 'C5-text-exit', 'text that left through `as_std_legacy` + lossy now leaves through `wire()`'],
        [qr/from_listed_row/, 'T6-listed-row', 'a cell pinning a non-canonical or relative spelling builds it at the listed-row door'],
        [qr/allowed-native-text/, 'T7-pin-directive', 'a `std::path` helper pin takes the per-site directive'],
    );
    for my $rule (@rules) {
        my ($re, $class, $note) = @$rule;
        return ($class, $note) if $before =~ $re || $after =~ $re;
    }
    return ('T1-typed-literal', 'a cell names its path typed: `app_path!`, `app_path_of_wire`, or the volume root') if $after =~ /app_path!|app_path_of_wire|\.root\(\)/;
    return ('F-fallout', 'an import, a doc line, or a type the rows above changed');
};
1;
