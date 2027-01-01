# What goes first

The first row is the account you last started, as long as it can still run. Everything below it is sorted by what you are about to lose.

## Waste

For each pool of quota:

1. The deadline is whichever comes first: its own weekly reset, an announced reset for everyone, or the day a banked reset expires.
2. The pace is what you used so far, divided by the time that has passed.
3. Waste is what will be left at the deadline if you keep that pace.

In the first twentieth of a window the pace is noise, so no waste is shown. If a reset lands within two days anyway, everything that is left counts as waste.

Antigravity has two pools. Its row shows Gemini. When Gemini is empty and the other models are not, the row shows those and says `others`. When both are empty, it shows the one that is back first. The lines under the list show both.

## Order

Rows with a flame come first. After that, waste close to its deadline beats the same waste further away: `score = waste * 24 / (24 + hours left)`. The published odds of a surprise reset raise the score by at most a fifth. A week too new to have a waste counts as half of what is left.

There are two states:

| Word | When |
| --- | --- |
| `COOK` | there is quota |
| `COOKED` | there is none until a reset |

A flame next to `COOK` means at least a quarter goes to waste within two days. An account we are still asking says `reading`, one we can't read says `no data`, and one that is signed out says `sign in`. When a new read fails, the row keeps its last number.

## Banked resets

A banked reset never changes the state. The `bank` column shows how many you hold. It lights up when it is time to use one: almost nothing is left, or it expires within six hours. It stays dim when a free reset comes first, which means one lands within a day and before the banked one expires.

## Resets for everyone

Each tool shows the best thing known about it: an announced reset, or else the chance of one today. Only a published forecast becomes a percentage.

## What it can't know

A percentage says nothing about the size of the plan. Ten percent of a large plan is more work than ten percent of a small one, and no tool reports the size.
