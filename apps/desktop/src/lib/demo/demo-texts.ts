/**
 * The words in the demo's home folder, by path. One made-up person's life with a few running threads: a trip to
 * Lisbon, a flat with no heating, a plant app that's half finished, a kitchen band, and a cat that isn't theirs.
 * What it may and may not say: `DETAILS.md` § "The sample home folder". `notes.md` only promises what the demo does.
 */
import { DEMO_HOME } from './demo-tree.js'

const H = DEMO_HOME

/** The same bytes in the project and its backup, so comparing the two folders has something to call equal. */
const CARGO_TOML = `[package]
name = "plant-watcher"
version = "0.1.0"
edition = "2024"

[dependencies]
`

/** Every letter says FAKE: it looks like mail to a real landlord. */
const letter = (body: string) => `FAKE: a sample letter for the Cmdr demo. Everyone in it is made up.

Example Homes AB
Sample Road 3, 222 33 Uppsala

${body}
Alex Example
Example Street 12, flat 4B
`

export const TEXTS: Readonly<Record<string, string>> = {
  [`${H}/notes.md`]: `# Start here

This is a pretend home folder with a real Cmdr around it. Open, rename, and delete whatever you like: every file is
made up, and a reload puts it all back.

The keys below are a Mac's. On Windows and Linux, press Ctrl for ⌘ and ⌃, and Shift for ⇧.

## Things to try

- **Read something.** Put the cursor on a file and press **F3**. **Esc** closes it. Links work too: here's
  [the trip to Lisbon](Documents/Travel/Itinerary.md).
- **Find the cat.** Press **⌘F** right here and type \`cat\`. It isn't my cat, but it turns up all over the place.
- **Find the space hog.** Something in Documents weighs 14 GB. Press **⌘F6** to sort by size, and follow the big
  numbers down.
- **Compare two folders.** Open \`Projects/plant-watcher\` in one pane and \`Backups/plant-watcher 2026-09\` in the
  other, then press **⇧F2**. Cmdr selects what's newer or missing.
- **Fix some names.** Press **⌘G**, type \`~/Music/Kitchen band/Takes\`, and press **Enter**. It's a crime scene.
  Select it all with **⌘A**, then press **⌃M**.
- **Scroll.** \`Pictures/Camera roll\` has 1,200 photos and no patience.

Hungry? There are [recipe ideas](Documents/Recipe%20ideas.md).
`,
  [`${H}/.zshrc`]: `# Prompt and history
export HISTSIZE=50000
setopt share_history
alias ll='ls -la'

# Past me found this funny. Present me agrees.
alias please='sudo'
alias plants='cd ~/Projects/plant-watcher && cargo run'
`,
  [`${H}/.gitconfig`]: `[user]
\tname = Alex Example
\temail = alex@example.com
[init]
\tdefaultBranch = main
`,
  [`${H}/.config/plant-watcher/config.toml`]: `# How to nag me about the plants
tone = "disappointed"
remind_every_hours = 6
quiet_days = ["Sunday"]
`,

  [`${H}/Desktop/todo.txt`]: `- [x] Book the trip to Lisbon
- [x] Water the plants
- [ ] Water the plants again (it turns out this is ongoing)
- [ ] Renew the passport
- [ ] Ask the landlord about the heating, politely, for the third time
- [ ] Find out whose cat this is
- [ ] Give the band takes names a stranger could sort
- [ ] Find out what's eating 14 GB of this disk
`,

  [`${H}/Documents/Budget 2026.csv`]: `month,rent_eur,food_eur,plants_eur,band_eur,travel_eur,comment
2026-01,1150,310,0,0,0,A sensible start
2026-02,1150,325,12,0,0,One small fern
2026-03,1150,298,34,0,0,The fern was lonely
2026-04,1150,340,18,60,0,We have a band now
2026-05,1150,315,9,140,0,The band has a drum now
2026-06,1150,322,0,25,0,The neighbors have earplugs now
2026-07,1150,360,22,0,0,Ice cream counts as food
2026-08,1150,351,0,0,214,Booked Lisbon
2026-09,1150,304,41,0,0,Bought a pot bigger than the oven
2026-10,1150,289,6,0,498,Lisbon
2026-11,1150,331,0,0,0,Three sweaters and still cold
`,
  [`${H}/Documents/Meeting notes.md`]: `# Spring campaign, 2026-11-18

Here: Lumen & Pine Studio, me, and a very loud coffee machine.

- The poster stays blue. We voted, and then we voted again.
- The brochure is eight pages. Nobody remembers who asked for eight.
- The photo shoot is paid: see [the invoice](Invoices/invoice-2026-11.pdf).

## Next steps

- [ ] Pick a photo where everyone's eyes are open
- [ ] Find out what "a bit more Tuesday" means as a color
- [x] End the meeting on time (we were four minutes early, and nobody knew what to do)
`,
  [`${H}/Documents/Recipe ideas.md`]: `# Recipe ideas

## Weeknight pasta

1. Boil the pasta.
2. Fry garlic in olive oil, add chili and lemon zest.
3. Toss, then finish with parsley and parmesan.

Basil would be nice too. See [the plants](../Projects/plant-watcher/plants.json) for why there isn't any.

## Overnight oats

Oats, milk, a spoon of yogurt, and berries. Into the fridge, done by morning.

## Soup of the week

Whatever is left, but warm. Serve in the kitchen, the only room with a working oven.
`,
  [`${H}/Documents/旅行の計画.txt`]: `旅行の計画

一日目: 東京に到着、浅草を散歩
二日目: 京都へ移動、清水寺
三日目: 奈良で鹿に会う
`,

  [`${H}/Documents/Flat/heating-log.csv`]: `date,time,indoor_c,radiator,wearing
2026-11-01,08:00,17.5,cold,one sweater
2026-11-03,08:10,17.0,cold,one sweater and a scarf
2026-11-06,07:55,16.5,made a noise,two sweaters
2026-11-10,08:05,16.0,cold again,two sweaters and a hat
2026-11-13,08:00,16.0,cold,the cat
2026-11-17,08:20,15.5,cold,"three sweaters, no cat"
2026-11-19,08:00,19.0,off (baked bread),one sweater
`,
  [`${H}/Documents/Flat/Letters/Letter to landlord.txt`]: letter(`2026-11-03

Hello,

The radiator in the living room is cold. Could you have a look when you're nearby?

Thank you,
`),
  [`${H}/Documents/Flat/Letters/Letter to landlord final.txt`]: letter(`2026-11-10

Hello again,

The radiator in the living room is still cold. It made a noise on Friday, which gave us all hope.
It's 16 degrees in here. I've started a log.

Could someone come this week?

Thank you,
`),
  [`${H}/Documents/Flat/Letters/Letter to landlord final 2.txt`]: letter(`2026-11-17

Hello, it's me,

The radiator and I have now spent two weeks together, and only one of us is trying.
It's 15.5 degrees in here. The log is attached. So is a drawing of me in three sweaters.

Tuesday or Thursday after four works for a visit. The neighbor's cat will let you in.

Warmly, which is more than I can say for the radiator,
`),

  [`${H}/Documents/Old laptop/Desktop/New folder/Untitled 1.txt`]: `test
test 2
is this thing saving
`,
  [`${H}/Documents/Old laptop/Desktop/New folder/New folder (2)/Sort this later/read me, future me.txt`]: `Hello, future me.

You followed the big numbers all the way down here. Well done.
The disk image next to this file is the whole old laptop, in case I ever need it. Have I ever needed it?

F8 deletes it. Be brave.
`,

  [`${H}/Documents/Travel/Itinerary.md`]: `# Lisbon, 2026-10-14 to 2026-10-18

| Day | What | How it went |
| --- | ---- | ----------- |
| Wednesday | Fly in ([boarding pass](Boarding%20pass.pdf)) | Window seat, over the wing |
| Thursday | Trams, all of them ([ticket](Tram%20ticket.pdf)) | The tram was full, so we walked the tram line |
| Friday | Castle, viewpoint, other viewpoint | A seagull took the sandwich |
| Saturday | The coast by train | Forgot the swimsuit, swam anyway |
| Sunday | Fly home | Everyone's plants survived, except the basil |

What I packed: [the packing list](Packing%20list.md). What it cost: [the budget](Lisbon%20budget.csv).

Back to [the notes](../../notes.md).
`,
  [`${H}/Documents/Travel/Packing list.md`]: `# Packing list

- [x] Passport (expires soon, see the to-do list)
- [x] Good shoes, because of the hills
- [x] Better shoes, because of the other hills
- [ ] Swimsuit
- [x] Four books, to read none of them
- [x] The charger
- [ ] The other charger
`,
  [`${H}/Documents/Travel/Lisbon budget.csv`]: `item,planned_eur,actual_eur,comment
Flights,180,214,Paid in August
Room,240,240,
Trams,20,6.80,Mostly walked
Food,120,168,Pastries are food
Pastries,0,41,Fine: pastries are a category
Sandwich for a seagull,0,7.20,Not planned
Souvenirs,20,35,A ceramic sardine
`,

  [`${H}/Downloads/plant care for pessimists.txt`]: `Plant care for pessimists

1. It's thirsty. Or it's drowning. Both look the same.
2. More light. Not that much light.
3. Yellow leaves mean something. Nobody will tell you what.
4. The cactus was fine before you helped.
5. Buy two. Name the second one the same.
`,

  [`${H}/Music/Kitchen band/Set list.md`]: `# Set list, kitchen, 2026-12-05

1. The radiator is lying
2. Someone else's cat
3. Eight pages (nobody asked)
4. Tram line, on foot
5. Quiet one, for the neighbors
6. Encore: the radiator is lying, but faster

Bring: guitar, the drum, two wooden spoons. The oven stays off until the last chorus.
`,
  [`${H}/Music/Playlists/Cooking.m3u`]: `#EXTM3U
../Kitchen band/Takes/take3 GOOD.m4a
../Kitchen band/Takes/TAKE 5 final final.m4a
../Rain sounds.flac
`,

  [`${H}/Pictures/Not my cat/cat visits.csv`]: `date,arrived,left,came_in_by,verdict
2026-09-12,18:02,18:09,balcony,Looked at me. Left.
2026-09-20,17:40,19:15,balcony,Sat on the keyboard and closed 14 tabs
2026-10-05,07:31,07:33,front door,Wrong flat
2026-10-19,20:10,23:58,suitcase,Missed me (missed the suitcase)
2026-11-06,06:45,09:00,balcony,Listened to the radiator with interest
2026-11-13,07:58,12:20,unknown,Warmer than two sweaters
2026-11-17,16:05,16:06,kitchen window,Heard the band. Left.
`,
  [`${H}/Pictures/Not my cat/cat portrait.svg`]: `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 240 240" width="720" height="720">
  <rect width="240" height="240" fill="#f4d58d" />
  <path d="M60 104 66 44l40 30h28l40-30 6 60c14 60-20 92-60 92s-74-32-60-92Z" fill="#3d405b" />
  <circle cx="94" cy="118" r="14" fill="#f2f7a1" />
  <circle cx="146" cy="118" r="14" fill="#f2f7a1" />
  <path d="M94 107v22M146 107v22" stroke="#1d1e2c" stroke-width="6" stroke-linecap="round" />
  <path d="m113 140h14l-7 8zM120 148c0 12-16 12-18 4M120 148c0 12 16 12 18 4" fill="#e07a5f" stroke="#e07a5f" stroke-width="3" />
  <path d="M84 142 40 134M84 150l-44 6M156 142l44-8M156 150l44 6" stroke="#f4f1de" stroke-width="2.5" />
  <text x="120" y="224" text-anchor="middle" font-family="sans-serif" font-size="14" fill="#3d405b">Not my cat</text>
</svg>
`,

  [`${H}/Projects/plant-watcher/.gitignore`]: `/target
`,
  [`${H}/Projects/plant-watcher/Cargo.toml`]: CARGO_TOML,
  [`${H}/Projects/plant-watcher/README.md`]: `# Plant watcher

Tells you which plant to water, in a tone of your choice.

- The code: [main.rs](src/main.rs)
- The plants: [plants.json](plants.json)
- The log: [watering.log](watering.log)
- What's missing: [the to-do list](TODO.md) (a lot)

\`\`\`sh
cargo run
\`\`\`

Status: half finished, and so is the watering.
`,
  [`${H}/Projects/plant-watcher/TODO.md`]: `# To do

- [x] Print something
- [x] Print something about plants
- [ ] Read \`plants.json\` instead of trusting my memory
- [ ] Notice when a plant is replaced by a younger one with the same name
- [ ] Remind the neighbor, not only me
- [ ] Tell "watered" apart from "rained on through an open window"

Back to [the readme](README.md).
`,
  [`${H}/Projects/plant-watcher/plants.json`]: `[
  { "name": "Gerald", "kind": "fern", "everyDays": 3, "lastWatered": "2026-11-18", "mood": "dramatic" },
  { "name": "Doris", "kind": "cactus", "everyDays": 30, "lastWatered": "2026-11-01", "mood": "fine, thanks" },
  { "name": "Basil II", "kind": "basil", "everyDays": 1, "lastWatered": "2026-11-19", "mood": "optimistic" },
  { "name": "Monty", "kind": "monstera", "everyDays": 7, "lastWatered": "2026-11-09", "mood": "owns the window now" }
]
`,
  [`${H}/Projects/plant-watcher/watering.log`]: `2026-10-13 21:14:03 INFO  Watered everyone, twice, before the trip
2026-10-14 08:00:00 WARN  Nobody is home
2026-10-15 08:00:00 WARN  Nobody is home
2026-10-16 08:00:00 WARN  Basil is thirsty
2026-10-17 08:00:00 WARN  Basil is very thirsty
2026-10-18 08:00:00 INFO  Basil isn't thirsty anymore
2026-10-19 17:32:40 INFO  Basil II joined the household
2026-11-01 08:04:12 INFO  Watered Doris (cactus, didn't ask)
2026-11-09 08:01:55 INFO  Watered Monty
2026-11-17 08:00:00 WARN  Monty is giving you a look
2026-11-18 08:03:27 INFO  Watered Gerald
2026-11-19 08:02:09 INFO  Watered Basil II
2026-11-20 08:00:00 WARN  Monty has stopped talking to you
`,
  [`${H}/Projects/plant-watcher/logo.svg`]: `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 96 96" width="480" height="480">
  <path d="M28 58h40l-5 28H33Z" fill="#c8553d" />
  <path d="M24 50h48v10H24Z" fill="#e07a5f" />
  <path d="M48 50V26M48 40C30 42 24 30 24 18c16 0 24 8 24 22ZM48 32c0-14 8-20 22-20 0 12-8 20-22 20Z" fill="#588157" stroke="#3a5a40" stroke-width="2" />
  <circle cx="42" cy="70" r="2" fill="#1d1e2c" />
  <circle cx="54" cy="70" r="2" fill="#1d1e2c" />
  <path d="M43 78q5-4 10 0" fill="none" stroke="#1d1e2c" stroke-width="2" stroke-linecap="round" />
</svg>
`,
  [`${H}/Projects/plant-watcher/src/main.rs`]: `//! Tells you which plant to water. Half finished, like the watering.

struct Plant {
    name: &'static str,
    every_days: u32,
    days_since_water: u32,
}

impl Plant {
    fn days_late(&self) -> u32 {
        self.days_since_water.saturating_sub(self.every_days)
    }
}

fn main() {
    // TODO: read plants.json instead of trusting my memory.
    let plants = [
        Plant {
            name: "Gerald",
            every_days: 3,
            days_since_water: 2,
        },
        Plant {
            name: "Doris",
            every_days: 30,
            days_since_water: 19,
        },
        Plant {
            name: "Basil II",
            every_days: 1,
            days_since_water: 1,
        },
        Plant {
            name: "Monty",
            every_days: 7,
            days_since_water: 11,
        },
    ];

    for plant in &plants {
        match plant.days_late() {
            0 => println!("{} is fine", plant.name),
            1 => println!("{} is giving you a look", plant.name),
            _ => println!("{} has stopped talking to you", plant.name),
        }
    }
}
`,

  [`${H}/Backups/plant-watcher 2026-09/Cargo.toml`]: CARGO_TOML,
  [`${H}/Backups/plant-watcher 2026-09/README.md`]: `# Plant watcher

Tells you which plant to water. Will be done by October.
`,
  [`${H}/Backups/plant-watcher 2026-09/plants.json`]: `[
  { "name": "Gerald", "kind": "fern", "everyDays": 3, "lastWatered": "2026-09-19", "mood": "dramatic" },
  { "name": "Doris", "kind": "cactus", "everyDays": 30, "lastWatered": "2026-09-02", "mood": "fine, thanks" },
  { "name": "Basil", "kind": "basil", "everyDays": 1, "lastWatered": "2026-09-20", "mood": "immortal" }
]
`,
  [`${H}/Backups/plant-watcher 2026-09/watering.log`]: `2026-09-02 08:11:46 INFO  Watered Doris (cactus, didn't ask)
2026-09-19 08:02:30 INFO  Watered Gerald
2026-09-20 08:01:12 INFO  Watered Basil
`,
  [`${H}/Backups/plant-watcher 2026-09/ideas from 2 am.txt`]: `- A plant that texts you
- A plant that texts the other plants
- A podcast hosted by Gerald
- Sleep
`,
  [`${H}/Backups/plant-watcher 2026-09/src/main.rs`]: `fn main() {
    println!("Hello, plants!");
}
`,

  [`${H}/Projects/website/README.md`]: `# Things I've kept alive

A tiny static site about my plants. The page is [index.html](index.html), the look is [styles.css](styles.css).

\`\`\`sh
python3 -m http.server 8080
\`\`\`
`,
  [`${H}/Projects/website/index.html`]: `<!doctype html>
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <title>Things I've kept alive</title>
    <link rel="stylesheet" href="styles.css" />
  </head>
  <body>
    <h1>Things I've kept alive</h1>
    <ul>
      <li>Gerald, a fern (so far)</li>
      <li>Doris, a cactus (no thanks to me)</li>
      <li>Basil, a <del>basil</del> memory</li>
    </ul>
    <!-- TODO: write the About page. What do I say about myself that Gerald can't? -->
  </body>
</html>
`,
  [`${H}/Projects/website/styles.css`]: `body {
  max-width: 40rem;
  margin: 4rem auto;
  font-family: system-ui, sans-serif;
  color: #344e41;
}

h1 {
  text-align: center;
}

del {
  opacity: 0.5;
}
`,
}

/** What's inside `Taxes 2025/Receipts.zip`. */
export const RECEIPTS: Readonly<Record<string, string>> = {
  'receipt fern.txt': 'FAKE receipt, for the Cmdr demo\n\nFern, small       12.00 EUR\n',
  'receipt friend for the fern.txt':
    'FAKE receipt, for the Cmdr demo\n\nCactus            9.00 EUR\nPot for cactus   25.00 EUR\n',
  'receipt wooden spoons.txt': 'FAKE receipt, for the Cmdr demo\n\nPercussion, two   4.00 EUR\n',
}
