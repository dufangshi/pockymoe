# Theme presets

Settings → Preferences → Appearance offers a **Theme** and a **Color mode**
(Light, Dark, System). Both are stored per browser. Studio and Terminal support both
modes; an imported pack may support only one, and then the color mode is fixed while
it is applied (see [theme packs](theme-packs.md#color-modes)).

| Theme | Look |
| --- | --- |
| Studio (静界, default) | Warm neutral navigation, soft line icons, quiet user bubbles, layered menus and sheets, forest-green actions and brick-red confirmations for destructive actions |
| Terminal (终端) | Monospace, square corners and hairlines; the transcript reads like a terminal log |

These two are the only themes this project maintains. Both are
[theme packs](theme-packs.md) in `themes/<id>/`, and more packs can be imported in
Settings. The choice is stored in `localStorage['pockymoe-theme-preset']`.

## Base styles

Packs restyle a base that needs no pack: `apps/supervisor-web/src/matter-theme.css`
for the outer pages and the shared UI's `styles/matter-workbench.css` for the
workbench and dialogs. Packs override the same tokens one step more specifically.
Some shared UI rules hard-code the base's slate neutrals; a pack that changes the
neutrals overrides those rules too (see
`themes/*/styles/tokens.css`).

The base (`data-theme-preset="classic"`) is not a theme to choose. It shows on its own
on [pinned screens](theme-packs.md#where-packs-do-not-apply) and when no built-in pack
can be loaded.

## Terminal

`tokens.css`, `shell.css`, `transcript.css` and `composer.css`, no fonts and no
capability flags: the system monospace stack, an ink-blue accent in light mode and
phosphor green in dark mode.

- The transcript keeps a 3-character gutter: `❯` marks a prompt (bold, no
  bubble), `●` an agent message; work lines, runs, changed files, the plan and the
  receipt line up with the text. Status tags read `[failed]`, a running operation
  blinks `▌`, and plan steps read `[x]`, `[>]` and `[ ]`.
- Each agent has a square key-cap emblem (`assets/agents/*.svg`) on thread rows and
  tabs; an idle status mark beside it is hidden.
- The current thread row is drawn inverse, the current tab has an accent top rule,
  and the composer is a framed prompt line with a `❯`.

## Archived themes

`themes/archive/` keeps two themes that are no longer built in, as files to import:

| File | Theme |
| --- | --- |
| `plum-pocket.pockytheme` | Plum Pocket (梅子口袋): plum chrome, mustard felt accents, rounded fonts and agent mascots |
| `classic-green.pockytheme` | Classic (经典): the original green-neutral workbench, with its palette fixed |

To use one, download the file and choose **Import…** in Settings → Preferences →
Appearance. A browser that had chosen Plum Pocket or Classic shows Studio; importing
the Plum Pocket file brings that choice back.

Archived packs are frozen. UI changes are not checked against them and they are not
updated for new controls, so parts of them may look unfinished over time. A test only
checks that the files still import. Do not edit them; to maintain one again, unpack it
into `themes/<id>/`.

## Checking a theme

Check both color modes on desktop and phone, including dialogs, menus, the
composer, code blocks and the outer pages. `e2e/settings-appearance.spec.ts`
covers switching and persistence, `e2e/theme-composer.spec.ts` the composer, and
`e2e/theme-packs.spec.ts` import, export, removal, the archived packs and
single-mode packs.
