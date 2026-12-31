<img alt="cook lists made-up Claude Code, Codex and Antigravity accounts. The one that wastes the most quota is on top." src=".github/assets/cook.png">

## Which account goes stale first?

```sh
brew install archee-studio/tap/anticook
cook
```

On Windows:

```powershell
scoop bucket add archee https://github.com/Archee-Studio/scoop-bucket
scoop install archee/anticook
```

You pay for Claude Code, Codex and Antigravity by the week, and what you don't use by the reset is gone. `cook` puts the account that is about to waste the most on top. Enter starts the real tool on it.

`cook --scene rush` shows it with made-up accounts. `cook doctor` finds what is wrong. Words after `--` go to the tool: `cook -- --resume`.

Agents have no screen, so they get `cook status --json`, and `cook --skill` teaches them the rest.

| Key | Does |
| --- | --- |
| 1, 2 | do what the top of the page says |
| type | search |
| Up, Down | choose an account |
| Left, Right | choose a tool |
| Shift+Tab | auto or yolo, and on the `colab` tab the GPU; remembered |
| Enter | cook |
| Delete | hide an account that is signed out, stop a Colab machine |
| Esc | clear the search, then quit |

**Yolo starts the tool with its permission checks off.** `cook` begins in auto and changes only when you do.

In the bar, full gray is used, thin dots go at your present pace, and red or white is wasted. The line is now, and it moves right. Under each tool are its next seven days, with a dot where an account resets.

With the [Colab CLI](https://github.com/googlecolab/google-colab-cli) installed there is a `colab` tab too: the units left and what is on. Enter picks the account your agents use and Shift+Tab the GPU, and they run `cook colab run train.py`.

[How it decides what goes first](docs/order.md) · [How it reads your quota](docs/reading.md) · [More than one account](docs/accounts.md)

## Your login stays where it is.

`cook` runs the tools you installed, unchanged, and asks each one through its own command line. It never opens, copies or sends a login, and it never moves your work to another account by itself. It is for your own accounts. Read the rules of each tool before you add a second one.

It is early. We use it on macOS. On Linux and Windows the tests pass, but nobody has worked with it there for a day yet, so [tell us what broke](https://github.com/Archee-Studio/anticook/issues).

With a [Nerd Font](https://www.nerdfonts.com) you get icons and round dots, without one plain text. If it guesses wrong, set `COOK_FONT` to `rich` or `plain`. It follows your terminal between light and dark.

## Leftovers

A good kitchen looks in the fridge before it goes to the market. What spoils tomorrow gets cooked tonight, and nobody calls it a sacrifice. It's just dinner, planned by someone who looked.

We got new kitchens and forgot the habit. A week of an agent's work is a strange thing to own: nobody can see it, it can't be saved, and on Friday afternoon it's gone without a smell. Somewhere there is a test nobody wrote, a bug from March, a tool a friend keeps asking for. It would have fit in what was left.

So look in the fridge first. Then cook something for somebody.

<sub>Claude Code, Codex, Antigravity and Colab belong to Anthropic, OpenAI and Google. None of them made or endorses this tool.</sub>
