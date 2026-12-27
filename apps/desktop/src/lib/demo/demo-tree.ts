/**
 * The demo's file system: one made-up person's slightly messy home folder, with something for each feature a visitor
 * may try (`DETAILS.md` § "The sample home folder" says which file is there for what). The words in the files:
 * `demo-texts.ts`; which files have real bytes at all: `demo-contents.ts`.
 */

export type DemoEntryKind = 'file' | 'dir' | 'symlink'

/** One entry of the in-memory volume the WASM engine lists. Parent folders are listed explicitly. */
export interface DemoEntry {
  path: string
  kind: DemoEntryKind
  size?: number
  modifiedMs?: number
  createdMs?: number
  symlinkTarget?: string
}

export const DEMO_VOLUME_ID = 'root'
export const DEMO_ROOT = '/'
export const DEMO_HOME = '/Users/you'

const DAY = 24 * 60 * 60 * 1000
/**
 * A fixed "now", so the demo's dates read the same for every visitor and in every test. The story's dates hang on it:
 * the Lisbon trip (2026-10-14, on the boarding pass) is over, and the newest invoice (2026-11-01) has arrived.
 */
export const DEMO_NOW = Date.UTC(2026, 10, 20, 12, 0, 0)

/** `size` counts only for a file without real bytes: the engine measures the others (`demo-contents.ts`). */
type Spec = [name: string, size: number, daysAgo: number]

/** What a file with real bytes lists as its size. */
const REAL = 0

/** Whole milliseconds: the engine refuses a fraction. */
const ago = (days: number) => DEMO_NOW - Math.round(days * DAY)

function files(dir: string, specs: Spec[]): DemoEntry[] {
  return specs.map(([name, size, daysAgo]) => ({
    // eslint-disable-next-line cmdr/no-raw-path-arithmetic -- the browser demo's own POSIX tree
    path: `${dir}/${name}`,
    kind: 'file',
    size,
    modifiedMs: ago(daysAgo),
  }))
}

function dirs(parent: string, names: string[], daysAgo = 3): DemoEntry[] {
  // eslint-disable-next-line cmdr/no-raw-path-arithmetic -- the browser demo's own POSIX tree
  return names.map((name, i) => ({ path: `${parent}/${name}`, kind: 'dir', modifiedMs: ago(daysAgo + i) }))
}

/** 1,200 numbered photos, so a visitor can feel how a big folder scrolls and sorts. */
function bigFolder(dir: string): DemoEntry[] {
  return Array.from({ length: 1200 }, (_, i) => ({
    // eslint-disable-next-line cmdr/no-raw-path-arithmetic -- the browser demo's own POSIX tree
    path: `${dir}/IMG_${String(i + 1).padStart(4, '0')}.heic`,
    kind: 'file',
    size: 1_800_000 + ((i * 7919) % 2_400_000),
    modifiedMs: ago(Math.floor(i / 40)) - (i % 40) * 60_000,
  }))
}

const H = DEMO_HOME

/** The same untouched file in the project and its backup, so the two have one date as well as the same bytes. */
const CARGO_TOML: Spec = ['Cargo.toml', REAL, 95]

export const demoEntries: DemoEntry[] = [
  ...dirs('', ['Users']),
  ...dirs('/Users', ['you']),

  // `notes.md` stays the only visible file here, and the last row (`demo-tree.test.ts` says who counts on it).
  ...dirs(H, ['Backups', 'Desktop', 'Documents', 'Downloads', 'Music', 'Pictures', 'Projects']),
  ...files(H, [
    ['.zshrc', REAL, 40.2],
    ['.gitconfig', REAL, 320],
    ['notes.md', REAL, 0],
  ]),
  ...dirs(H, ['.config'], 94),
  ...dirs(`${H}/.config`, ['plant-watcher'], 94),
  ...files(`${H}/.config/plant-watcher`, [['config.toml', REAL, 94.1]]),

  // An older copy of `Projects/plant-watcher`: compare the two.
  ...dirs(`${H}/Backups`, ['plant-watcher 2026-09'], 61),
  ...dirs(`${H}/Backups/plant-watcher 2026-09`, ['src'], 61),
  ...files(`${H}/Backups/plant-watcher 2026-09`, [
    CARGO_TOML,
    ['README.md', REAL, 80.3],
    ['ideas from 2 am.txt', REAL, 72.4],
    ['plants.json', REAL, 61.2],
    ['watering.log', REAL, 61.2],
  ]),
  ...files(`${H}/Backups/plant-watcher 2026-09/src`, [['main.rs', REAL, 81]]),

  ...files(`${H}/Desktop`, [
    ['Screenshot 2026-11-19 at 14.02.11.png', REAL, 0.9],
    ['cat on the keyboard.heic', 2_204_118, 60.8],
    ['todo.txt', REAL, 0.1],
  ]),

  ...dirs(`${H}/Documents`, ['Flat', 'Invoices', 'Old laptop', 'Taxes 2025', 'Travel']),
  ...files(`${H}/Documents`, [
    ['Annual report.pdf', REAL, 212],
    ['Budget 2026.csv', REAL, 5.3],
    ['Lease agreement.pdf', REAL, 322],
    ['Meeting notes.md', REAL, 1.9],
    ['Recipe ideas.md', REAL, 30.7],
    // A non-Latin name, so Brief mode's column widths get measured on more than ASCII.
    ['旅行の計画.txt', REAL, 6.6],
  ]),
  ...dirs(`${H}/Documents/Flat`, ['Letters'], 2),
  ...files(`${H}/Documents/Flat`, [['heating-log.csv', REAL, 1.1]]),
  ...files(`${H}/Documents/Flat/Letters`, [
    ['Letter to landlord.txt', REAL, 16.9],
    ['Letter to landlord final.txt', REAL, 9.8],
    ['Letter to landlord final 2.txt', REAL, 2.7],
  ]),
  ...files(`${H}/Documents/Invoices`, [
    ['invoice-2026-01.pdf', REAL, 292],
    ['invoice-2026-02.pdf', REAL, 261],
    ['invoice-2026-03.pdf', REAL, 233],
    ['invoice-2026-10.pdf', REAL, 49.1],
    ['invoice-2026-11.pdf', REAL, 18.2],
  ]),
  // A deep folder, with the biggest file of all at its end.
  ...dirs(`${H}/Documents/Old laptop`, ['Desktop'], 2_560),
  ...dirs(`${H}/Documents/Old laptop/Desktop`, ['New folder'], 2_560),
  ...files(`${H}/Documents/Old laptop/Desktop/New folder`, [['Untitled 1.txt', REAL, 2_970]]),
  ...dirs(`${H}/Documents/Old laptop/Desktop/New folder`, ['New folder (2)'], 2_560),
  ...dirs(`${H}/Documents/Old laptop/Desktop/New folder/New folder (2)`, ['Sort this later'], 2_560),
  ...files(`${H}/Documents/Old laptop/Desktop/New folder/New folder (2)/Sort this later`, [
    ['old-laptop-disk.img', 14_623_887_360, 2_560],
    ['read me, future me.txt', REAL, 2_559.9],
  ]),
  ...files(`${H}/Documents/Taxes 2025`, [
    ['Receipts.zip', REAL, 208],
    ['Tax return 2025.pdf', REAL, 206],
  ]),
  ...files(`${H}/Documents/Travel`, [
    ['Boarding pass.pdf', REAL, 38.1],
    ['Itinerary.md', REAL, 32.4],
    ['Lisbon budget.csv', REAL, 32.2],
    ['Packing list.md', REAL, 38.6],
    ['Tram ticket.pdf', REAL, 36.4],
  ]),

  // `Cmdr.dmg` stays the first row and a big file the second (`demo-tree.test.ts`).
  ...files(`${H}/Downloads`, [
    ['Cmdr.dmg', 38_402_118, 0.2],
    ['every tram stop in Europe.sqlite', 120_448_910, 40],
    ['IMG_4417.heic', 2_911_204, 60.8],
    ['IMG_4417 (1).heic', 2_911_204, 60.7],
    ['IMG_4417 (2).heic', 2_911_204, 60.6],
    ['invoice-2026-11 (1).pdf', REAL, 18.1],
    ['is this your cat (poster).heic', 1_804_377, 24],
    ['plant care for pessimists.txt', REAL, 95.5],
    ['podcast-episode-42.mp3', 54_120_448, 15],
  ]),

  ...dirs(`${H}/Music`, ['Kitchen band', 'Playlists']),
  ...files(`${H}/Music`, [
    ['Morning run.m4a', 7_441_002, 145],
    ['Rain sounds.flac', 120_004_331, 190],
  ]),
  ...dirs(`${H}/Music/Kitchen band`, ['Takes'], 12),
  ...files(`${H}/Music/Kitchen band`, [
    ['Rehearsal (forgot to press stop).wav', 4_218_019_884, 160],
    ['Set list.md', REAL, 3.6],
  ]),
  // Names to fix with Multi-Rename.
  ...files(`${H}/Music/Kitchen band/Takes`, [
    ['take 1.m4a', 4_102_877, 26],
    ['Take_02.m4a', 4_390_120, 26],
    ['take3 GOOD.m4a', 4_233_561, 19],
    ['take 4 (the cat walked in).m4a', 1_120_448, 19],
    ['TAKE 5 final.m4a', 4_502_019, 12],
    ['TAKE 5 final final.m4a', 4_502_377, 12],
  ]),
  ...files(`${H}/Music/Playlists`, [['Cooking.m3u', REAL, 11.5]]),

  ...dirs(`${H}/Pictures`, ['Camera roll', 'Lisbon 2026', 'Not my cat', 'Wallpapers']),
  ...bigFolder(`${H}/Pictures/Camera roll`),
  ...files(`${H}/Pictures/Lisbon 2026`, [
    ['a different cat.heic', 2_710_339, 35.2],
    ['another hill.heic', 3_640_118, 36],
    ['hill.heic', 3_811_902, 36.1],
    ['seagull, after.heic', 2_402_551, 35.05],
    ['seagull, before.heic', 2_390_014, 35.1],
    ['the first hill, from the second hill.heic', 3_902_266, 35.9],
    ['tram.heic', 3_104_487, 36.3],
    ['tram, leaving without us.heic', 2_988_730, 36.29],
  ]),
  ...files(`${H}/Pictures/Not my cat`, [
    ['cat.heic', 2_301_554, 69.7],
    ['cat again.heic', 2_287_130, 61.7],
    ['cat in the suitcase.heic', 2_655_902, 31.6],
    ['cat portrait.svg', REAL, 23.3],
    ['cat visits.csv', REAL, 2.8],
  ]),
  ...files(`${H}/Pictures/Wallpapers`, [
    ['aurora.jpg', REAL, 300],
    ['fjord.jpg', REAL, 310],
    ['forest.jpg', REAL, 320],
  ]),

  ...dirs(`${H}/Projects`, ['plant-watcher', 'website']),
  ...dirs(`${H}/Projects/plant-watcher`, ['src']),
  ...files(`${H}/Projects/plant-watcher`, [
    ['.gitignore', REAL, 95],
    CARGO_TOML,
    ['README.md', REAL, 9.4],
    ['TODO.md', REAL, 4.5],
    ['logo.svg', REAL, 27.3],
    ['plants.json', REAL, 1.1],
    ['watering.log', REAL, 0.1],
  ]),
  ...files(`${H}/Projects/plant-watcher/src`, [['main.rs', REAL, 3.2]]),
  ...files(`${H}/Projects/website`, [
    ['README.md', REAL, 119],
    ['index.html', REAL, 31.4],
    ['styles.css', REAL, 118],
  ]),
]
