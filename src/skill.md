---
name: cook
description: See how much quota is left on this person's Claude Code, Codex, Antigravity and Colab accounts, and run code on a Colab GPU on the account they picked. Use when you need a GPU, or when asked about quota, units or resets.
---

# cook

`cook` alone opens a screen for a person. Use the commands below instead.

## See what is left

```sh
cook status --json
```

It takes a few seconds, and an answer is good for five minutes. `state` is `cook`, `cooked` (empty), `on` (a Colab machine is running), `signed out` or `no data`. Times are UTC. A Colab row has `units` and `picked`.

## Use a GPU

`cook colab` is Google's Colab CLI on the account and the GPU the person picked. Every command of that CLI works. `run` and `new` get the picked GPU and a name when you give none; the picked row of `cook status --json` says which one.

```sh
cook colab run --timeout 0 train.py --epochs 3
```

`run` rents a machine, runs the file and gives the machine back. Prefer it.

To keep a machine between steps, name it, and stop it even when a step failed:

```sh
cook colab new -s work
cook colab exec -s work -f step.py
cook colab download -s work /content/out.bin out.bin
cook colab stop -s work
```

`cook colab skill` prints Google's own page with the rest.

## Rules

- Leave `--gpu` out. Name one only when the person asked for it; an A100 burns units many times faster than a T4.
- A machine costs units until it is stopped. End with `cook colab sessions`, and stop what you started and nothing else.
- When the units are gone or Google refuses a machine, stop and tell the person. Never change the account to get more: Colab forbids that.
- When it asks for a login, stop and tell the person to open `cook`.
