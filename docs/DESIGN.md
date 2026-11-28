# Art Lab page: design tokens

The working set of design tokens, so the page is
calm, dark and readable on a phone. Nothing here is final.

## Idea

One graphics card, two engines that cannot share it. The page always shows in
one sentence who has the card and what happens next. That line is the only
"loud" thing; everything else is quiet lists and square pictures.

## Colour

| Token | Value | Used for |
|---|---|---|
| `--bg` | `#1b1e24` | page background (dark slate, not black) |
| `--surface` | `#242830` | panels, inputs, rows |
| `--line` | `#363c48` | borders, dividers |
| `--text` | `#e8eaee` | body text (contrast on bg 12.9:1) |
| `--muted` | `#9ba4b4` | secondary text (contrast on bg 6.6:1) |
| `--accent` | `#e0a94f` | the card line, primary buttons, picked pictures (amber, from G0ter's eye lens) |
| `--accent-ink` | `#1b1e24` | text on accent |
| `--ok` | `#7fc99a` | done, engine up |
| `--warn` | `#e5805f` | failed, errors |
| `--focus` | `#8fc3ff` | keyboard focus ring |

Light mode is not in M1 (the page is used in the evening, in the dark).

## Type

One family: the system sans stack
(`ui-sans-serif, system-ui, "Segoe UI", Roboto, "Helvetica Neue", Arial, sans-serif`).
No web fonts, no second face.

| Token | Size / line | Role |
|---|---|---|
| `--t-1` | 26 px / 1.2 | screen title |
| `--t-2` | 20 px / 1.25 | section title |
| `--t-3` | 16 px / 1.5 | body, buttons, inputs |
| `--t-4` | 14 px / 1.45 | secondary lines, times |

Sentence case everywhere. No all-caps labels, no eyebrow labels.

## Spacing and shape

`--s-1` 4 px, `--s-2` 8 px, `--s-3` 12 px, `--s-4` 16 px, `--s-5` 24 px, `--s-6` 32 px.
Page gutter 16 px on a phone, content max 880 px wide on a desktop, left aligned.
Corners: 6 px on inputs and buttons, 4 px on pictures. No shadows.

## Motion

Only the status dot pulses while a job runs. Everything else changes in place.
`prefers-reduced-motion: reduce` turns the pulse off.

## Writing

Short plain labels, one sentence for status, errors say what to do.
Buttons say what happens: "Make face close-up", "Pause Heretic for this job",
"Use as canon face", "Import folder".
