# anticook

`cook` lists a person's Claude Code, Codex, Antigravity and Colab accounts, puts the quota that goes stale first on top, and starts the real tool on it.

We build the agents that build the machines that build the world, so that more people get to build and more places get the pump. Its part: nobody's paid work expires unused.

## Where things are

| Path | Holds |
| --- | --- |
| `src/quota.rs` | the one shape every tool's quota takes |
| `src/report.rs` | `cook status --json` |
| `src/skill.md` | `cook --skill`, the page an agent reads |
| `src/tools` | one file per tool: its folders, its questions, its flags, and its answer turned into `Quota` |
| `src/shell.rs` | runs a tool, gives up in time, and leaves nothing running |
| `src/news.rs` | public resets and the forecast |
| `src/reader.rs` | asks the rows on top first, queues the rest, and hands over answers as they come |
| `src/runs.rs` | what agents did on Colab, from the history its CLI keeps |
| `src/store.rs` | what it remembers between runs |
| `answers` | a real answer of each tool with the numbers changed, named by version |
| `src/burn.rs` | what goes first, and why |
| `src/screen/mod.rs` | keys, mouse and the loop |
| `src/screen/advice.rs` | what the page tells you to do: the orders on top and the notes on the chosen account |
| `src/screen/page.rs` | the page |
| `src/screen/theme.rs` | asks the terminal if it is light or dark |
| `src/screen/shade.rs` | the colors, their light twins, and fewer colors for older terminals |
| `src/screen/font.rs` | whether this computer can show Nerd Font icons |
| `src/mock.rs`, `mock` | made-up accounts in the same shape, moved to the current time |
| `src/login.rs` | makes a folder for a new account and opens the tool's own login, away from the others |
| `src/doctor.rs` | `cook doctor` |
| `docs/order.md` | the rule behind the order |
| `docs/accounts.md` | more than one account, and how the logins stay apart |
| `docs/release.md` | how a version gets out |
| `docs/reading.md` | what it asks, when, and what it keeps |

## The seam

```text
claude text ─┐
codex JSON  ─┼─▶ tools::Home::read ─▶ Quota ─▶ burn::rank ─▶ screen
agy JSON    ─┘
```

Only `src/tools` knows what a tool prints. When one changes its answer, save the new answer in `answers`, fix that one file, and touch nothing else. An answer it can't read is `Trouble`, and the row says `no data`.

## Rules

- Run the unmodified tools. Never read, copy, store or send a login.
- One Colab account is picked at a time, and only the person changes it on the screen. No flag, no switch when it is empty.
- Never spend a banked reset, sign in, or turn on yolo unless the person asks for it.
- A number we could not read is shown as unknown. Never guess one.
- Crimson is quota that goes to waste, `COOKED`, and yolo. Resets are steel, Colab is amber. There is no other color.
- Nothing stands between a person and the list: it draws at once, and numbers fill in as they come.
- Nothing moves when a person chooses another row or tool. A test holds that.
- Without a Nerd Font the screen is plain ASCII. A test holds that.
- Times are kept in UTC and shown in the time zone of the machine.
- It works on macOS, Linux and Windows. Say which of them you tried.
- An email is masked wherever it is shown, `c…f@ex…`: enough to tell two accounts apart, and safe to share a screen. A test holds that.
- Made-up accounts use `example.com`.
- The only picture here is a screenshot of made-up accounts.
- No comments in code. The reason for something goes in `docs`.
- Commits and pull request titles read `type(scope): what changed`.
- Commits, pull requests and issues credit people only.

## Check

`just check` needs [just](https://just.systems) and [Bun](https://bun.sh). `just test` needs [Rust](https://rustup.rs).

Both must pass on your computer before a pull request. GitHub runs them on macOS, Linux and Windows after a merge. A pull request from a fork is checked there too, once one of us starts it.
