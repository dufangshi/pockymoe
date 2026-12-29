# Theme packs

A theme pack restyles the Web UI: tokens, layout, fonts and agent art. Settings →
Preferences → Appearance lists the built-in packs (Studio, the default, and
Terminal) and the packs imported into this browser. Each card has
Export (every pack) and Remove (imported packs only); **Import…** takes a
`.pockytheme` file. The choice and the imported packs are stored per browser.
The built-in and archived themes are described in [theme presets](theme-presets.md).

A pack keeps the meanings set by the [UI and interaction principles](ui-principles.md):
it may redraw status marks, icons and small controls, but every status stays
recognizable by shape alone, menus, windows and copy behave the same, and text
stays aligned on the shared baseline in the pack's fonts.

Marks for work in progress move; every other status is static. The shared UI owns
the five motions (`--status-motion-turn`, `-breathe`, `-wave`, `-flip` and `-blink`,
[ui-principles](ui-principles.md) §6). A pack that redraws a mark keeps its
motion or picks another of the five, as Terminal does with its blinking cursor
block; it defines no status keyframes of its own and never animates a shadow, a
colour or a size, which would repaint on every frame. Only bounded, short
request/loading indicators use the explicit `request-spin` and
`request-pulse` classes; these honour reduced motion. The allowed animations and
request uses are enforced by `statusAnimation.test.ts`.

Answers and Markdown previews keep their structure: headings stay larger and
bolder than body text (the shared UI sets h1 1.25em, h2 1.125em, h3 1.0625em,
h4 1em semibold, h5/h6 0.9375em muted) and lists keep their markers. A pack may
redraw markers (Terminal uses `- ` and `1.`), but one that hides a list's markers must draw its own; Web's
`themeMarkdownMarkers.test.ts` checks this.

The terminal cursor is steady even when terminal output requests a blink.
Mermaid embeds static edge styling in its SVG, including expanded images.

<a id="where-packs-do-not-apply"></a>
**Two screens always show the base styles, without a pack: the relay admin
console and public share pages.** The admin console is an operations tool shared by whoever runs the
relay, so it keeps one fixed look that its charts, tables and status marks were
drawn for, instead of following a pack chosen for the workbench. A public share
(`/s/{id}`) looks the same to every reader, whatever pack their browser has
saved. While either is open, `pinTheme` in the registry applies the base without
touching the stored choice, other tabs or the Settings selection. The console's
light or dark mode follows the color mode setting; a share's comes from the link
(the sharer's mode when it was created). In both, a single-mode pack does not
fix the mode. Leaving the screen puts the chosen pack back at once.

Packs hold no JavaScript. Their CSS is checked and rewritten so that it cannot
reach the network, but a pack can still hide or restyle any part of the page, so
import only packs you trust.

## Format

A `.pockytheme` file is a zip archive (stored or deflated entries). A zip of a
single folder that holds `theme.json` also works. Built-in packs use the same
layout as folders under `themes/<id>/` in this repository.

```
theme.json        manifest (required)
styles/*.css      stylesheets, applied in manifest order
assets/**         images (webp, png, jpg, gif, avif, svg) and fonts (woff2, woff)
preview.webp      optional card image; the card shows the swatches otherwise
LICENSE, *.txt    optional licence texts (fonts keep their own)
```

`theme.json`, schema 1:

```json
{
  "schema": 1,
  "id": "evening-ink",
  "name": { "en": "Evening Ink", "zh-CN": "夜墨" },
  "description": { "en": "…", "zh-CN": "…" },
  "version": "1.0.0",
  "author": "You",
  "license": "MIT; fonts OFL-1.1",
  "engine": ">=0.14.50",
  "modes": ["light", "dark"],
  "swatches": ["#2f1a3b", "#fbf4e8", "#e8a93a", "#f0e0f4"],
  "chrome": { "light": "#2f1a3b", "dark": "#170d1d" },
  "styles": ["styles/tokens.css", "styles/shell.css"],
  "fonts": [{ "family": "Nunito", "src": "assets/fonts/nunito-latin.woff2", "weight": "400 800" }],
  "agents": {
    "default": { "avatar": "assets/agents/agent.webp" },
    "claude": { "avatar": "assets/agents/claude.webp", "peek": "assets/agents/composer-peek-claude.webp" }
  },
  "features": ["composer.richMenus", "transcript.agentByline"],
  "preview": "preview.webp"
}
```

| Field | Rules |
| --- | --- |
| `schema` | `1` |
| `id` | lowercase words joined by `-`; `classic`, `default`, `none`, `system`, `light`, `dark` and built-in ids are taken. Importing a pack with the id of an imported pack replaces it. |
| `name`, `description` | a string or a map of locales (`en`, `zh-CN`, …); the UI picks the locale, its language, then English |
| `version` | `1.2.3` (optionally `-pre` or `+build`) |
| `author`, `license`, `engine` | optional text. `engine` is the Pockymoe range the pack was made for; it is shown on the card and not enforced. |
| `modes` | `light` and/or `dark` (default both). A pack with one mode always shows in it; see [color modes](#color-modes). |
| `swatches` | up to 6 hex colors for the card |
| `chrome` | hex `<meta name="theme-color">` per mode |
| `styles` | 1–32 stylesheets, applied in this order |
| `fonts` | up to 16 `@font-face` rules: `family`, `src` (woff2/woff), optional `weight` (`400` or `"400 700"`) and `style` |
| `agents` | art per [agent key](#agent-art): `avatar` and `peek` images; `default` covers every other agent |
| `features` | [capability flags](#capability-flags); unknown flags are kept and ignored |

Unknown top-level fields are ignored, so a newer pack still loads.

### Color modes

A pack that lists both modes follows the color mode setting. A pack that lists
one mode fixes the page to that mode while it is applied, whatever the setting:
`data-theme-effective`, `color-scheme`, the theme-color meta (from `chrome`) and
the terminal, editor and code block palettes all use the pack's mode, so its
stylesheets only need rules for that mode. The setting itself is kept and comes
back with a pack that has both modes. Settings shows the color mode control
disabled with "Light only" (or "Dark only"), and the pack's card shows a small sun
or moon.

### Limits

64 files, 8 MB uncompressed in total, 10 MB archive, 1 MB per stylesheet, 64 KB
`theme.json`, 200-character paths. Paths are relative with forward slashes: no
`..`, `.` or empty segments, absolute paths, drive letters, backslashes, `?`, `#`,
`%`, quotes or control characters, and no two names that differ only in case.
Images and fonts must start with the bytes of their type. Encrypted, zip64 and
multi-disk archives are refused, and a deflated entry that grows past its
declared size stops at once.

## Stylesheets

Every top-level selector starts from `:theme`, the pack's root. The loader
rewrites it to `:root[data-theme-preset="<id>"]`, so rules apply only while the
pack is selected. Mode variants use `:theme[data-theme-effective='dark']` (or
`'light'`). Add `:root` to raise specificity, for example `:root:root:theme`.

```css
:root:root:theme { --theme-accent-solid: #e8a93a; }
:theme[data-theme-effective='dark'] .thread-ui-shell { --thread-gc-bg: #1d1124; }
:theme .matter-thread-avatar { display: block; background: var(--theme-agent-avatar) center / cover; }
:theme .product-title::before { background: url("asset:assets/pockymoe-icon.png") center / cover; }
@keyframes hop { to { transform: translateY(-2px); } }
@media (max-width: 640px) { :theme .matter-topbar { height: 48px; } }
```

- `url("asset:<path>")` names a pack file. Built-in packs resolve it to
  `/themes/<id>/<path>?v=<hash>`; imported packs to a `blob:` URL (images) or a
  `data:` URL (fonts, because the relay's content security policy allows
  `font-src data:` and not `blob:`). Strings in `image-set()` follow the same rule.
- `data:` URLs are allowed for `image/*` and `font/*`.
- `@keyframes` names and `@font-face` families, including the manifest `fonts`,
  are prefixed with `<id>--`. References in `animation`, `animation-name`,
  `font`, `font-family` and custom properties are rewritten, so write the plain
  names (`font-family: 'Nunito'`, `animation: hop 1s`).
- Allowed at-rules: `@media`, `@supports`, `@container` (also nested), and at the
  top level `@keyframes` and `@font-face`. `@charset` is dropped.
- Rejected, with the file and line in the error: `@import`, `@namespace` and any
  other at-rule; a `url()` or `src()` that is not `asset:` or an image/font
  `data:` URL (remote, protocol-relative, host-absolute and relative URLs
  included); `expression()`, `javascript:` and `vbscript:`; `behavior` and
  `-moz-binding`; escaped function, at-rule and property names; `url()` in
  selectors; blocks nested deeper than 24.

The compiler parses the CSS (tokens after CSS Syntax Level 3, escapes resolved)
rather than matching text, so escape tricks such as `u\72l(` are caught.

## Stable contract

A pack may rely on these. Selectors outside them (internal class names, lucide
icon classes, `data-slot`) work but can change between releases.

**Tokens.** `--theme-*` and `--app-*` (main app), `--matter-*` and
`--thread-gc-*` (shared UI, on `.thread-ui-shell` and `.thread-graph-dialog`),
and `--git-lane-1` … `--git-lane-6`, `--git-lane-fg` and `--git-graph-radius`
for the Git commit graph lanes and cards.
Palettes painted by JavaScript read optional hex colors from CSS and re-read them
when the theme changes: `--terminal-bg`, `--terminal-fg`, `--terminal-cursor`,
`--terminal-selection` on `.terminal-panel`; `--editor-*` on an ancestor of the
Monaco editor and diff view; `--shiki-*` for code blocks with the
`code.cssSyntaxPalette` flag.

**Scrollbars.** Every scrolling box draws the same scrollbar from these tokens,
set on `:root` per mode: `--scrollbar-thumb-idle` (the box is not pointed at),
`--scrollbar-thumb` (it is), `--scrollbar-thumb-hover`, `--scrollbar-thumb-active`;
the shape `--scrollbar-size` (gutter, default 8px), `--scrollbar-inset` and
`--scrollbar-inset-hover` (space around the thumb, 2px and 1px), `--scrollbar-radius`; and an
optional rail shown while the box is pointed at, `--scrollbar-rail-y` and
`--scrollbar-rail-x` (a `background` value). Do not set `scrollbar-width` or
`scrollbar-color` except `scrollbar-width: none`: Chromium then draws the system
bar instead. Touch-only devices keep the platform's overlay indicator.
Lists that grow in place (the sidebar, Git file lists, the inbox, settings) keep
the bar's gutter reserved, so a bar appearing never moves them. The sidebar pulls
that gutter into its own padding by `--sidebar-scroll-pull` (default
`--scrollbar-size`); a pack whose sidebar padding is narrower than its bar sets
a smaller value.

**Thread rows.** The workbench places a row's ⋯ and its agent-thread count;
a pack only gives measures, on `.matter-thread-entry`: `--row-inset` (the
link's end padding, default 10px, 8px in the desktop sidebar) and `--row-line2`
(how far the second line's middle sits below the row's: half the title's line
height plus the gap between the lines; 9.5px, 8px in the desktop sidebar). `--row-controls` (room kept for always-shown controls) and
whether the ⋯ shows at rest belong to the layout; a pack does not set them or
the link's end padding. An invisible `matter-agent-ghost` in the second line
keeps the count's room: a pack that restyles `matter-agent-toggle`'s font gives
the ghost the same font.

**Document attributes.** `<html>` carries `data-theme-preset` (the pack id, or
`classic` for the base styles), `data-theme-features` (the pack's flags, space separated) and
`data-theme-effective` (`light` or `dark`).

**Status styling.** Use the semantic status attributes already on the indicator.
Keep running map tiles and sections at a full-colour 1.5px inset ring in
`--thread-map-live`, and running avatar tabs at a 2px ring; the breathing halo
around it is the avatar's `::after`. Keep the running agent badge green, live dots
filled, and active transcript text plain rather than gradient-clipped. The
`--status-motion-*` properties turn to `none` with reduced motion, so a pack needs
no reduced-motion rule for a mark; its resting shape must be complete.

**Neutral hooks** that the base styles ignore:

- outer pages: `data-page` on the page root (`workspaces`, `devices`,
  `relay-portal`, `relay-guide`, `login`, `account`, `admin`,
  `thread-import`, `port-preview`);
- relay admin console: none. The console and its sign-in (`/relay-admin`)
  always show the base styles, in the light or dark mode the browser chose, whatever
  pack is selected (see below);
- settings: `settings-hint` on help text a pack may hide, `settings-note` on
  text that carries meaning (safety warnings, where a choice is saved, what a
  plugin does), which a pack may restyle but must keep visible,
  `settings-choice-group`,
  `settings-harness-picker`, `settings-harness-switch`, `settings-harness-row`;
  the theme cards are `theme-preset-card`, `theme-preset-option`,
  `theme-preset-name`, `theme-preset-meta`;
- workbench: `.matter-thread-avatar[data-agent]` on thread rows, tabs and
  grouped-tab menus (shown at 16×16 by default with the built-in harness tiles;
  packs can resize, restyle or hide it), `matter-agent-threads`,
  `matter-agent-threads-summary`, `matter-agent-threads-menu`,
  `matter-agent-threads-item`, `matter-drawer-tools`, and `--load` (0–100)
  inline on each device-monitor reading;
- composer: the form's `data-agent` and `data-composer-busy`, `data-send-intent`
  on the send button (`send`, `queue`, `goal`), `data-toolbox-action` on toolbox
  rows, `data-effort`, `data-variant`, `thread-composer-usage-tag`;
  `composer-plan-chip` (`data-open`), `composer-branch-line`,
  `thread-subscription-usage` with `data-pace="short"` when it warns, colored by
  `--usage-pace-short`;
- transcript: `data-turn-status` on turns, `.thread-usage-details` and
  `.thread-usage-details-total` for the token and price breakdown;
- Explorer: `workspace-node-icon is-<kind>`, `workspace-file-alert`, and the
  uncommitted-change marks `change-letter[data-change]` (also in Git) and `change-dot`;
- thread map: `thread-map-dialog`, `thread-map-section` (`data-kind` `device` or
  `workspace`), `thread-map-tile`, both with `data-heat` (0–4) and `data-running`;
  `thread-map-agent[data-agent]` (shows `--theme-agent-avatar` from the active
  pack or the shared UI's built-in tiles, falling back to a monogram only when
  `--theme-agent-avatar` is `none` or unavailable); `thread-map-usage` (tokens and the price button),
  `thread-map-children` (the agent-thread button) and `thread-map-group` (a thread
  opened up into its agent threads); `--thread-map-heat` (default the accent),
  `--thread-map-tile` (the unheated fill), `--thread-map-spark` (the hourly bars)
  and `--thread-map-age-0` … `--thread-map-age-4` (the age pie, fresh to old);
- phone one-handed layout: the workbench's `has-phone-dock`, `is-left-handed`
  and `is-typing`; `.matter-topbar.is-status-only` (its readings keep their own
  size under a pack's top bar button rules); `matter-phone-dock`,
  `matter-phone-thread`, `matter-phone-panes`, `matter-phone-more`,
  `matter-phone-pins`, `matter-phone-sheet`; the turn strip `thread-jump-nav`
  (also `thread-jump-latest-badge`, its old name) with `data-following`; the
  drawer's `data-dragging` while it follows a finger; the composer-and-dock panel paints
  `--matter-dock-surface` and `--matter-dock-edge` (default `--matter-chrome`
  and `--theme-border`);
- icons: `data-icon="<name>"` on the icon `<svg>` names what it stands for, so a
  pack can draw its own glyph as a mask over `currentColor` (see below).

**Icon names.** The same name means the same thing wherever it appears; the
button around the icon keeps its label and state (`aria-pressed`,
`aria-expanded`), and a filled shortcut star keeps `fill="currentColor"`.

| Area | Names |
| --- | --- |
| Rail, tabs row and phone top bar | `sidebar`, `back`, `forward`, `home`, `search`, `chat`, `terminal`, `explorer`, `thread-map`, `harness-panel`, `settings`, `notifications`, `help`, `close`; device monitor `cpu`, `memory`, `gpu` |
| Thread list and tabs | `shortcuts` (section), `shortcut` (thread star), `new-thread`, `thread-tools`, `agents`, `automations`, `split`, `restore`; thread actions `ports`, `share-link`, `sharing`, `download`; thread menu `more`, `open`, `copy`, `rename`, `delete` |
| Transcript | sent-message action `edit-from-here` |
| Composer | `attach`, attach menu `photo`, `file`; toolbox rows `plan`, `goal`, `fast`, `compact`, `fork`, `skills`, `mcp`, `hooks`, `harness`, `prompt`, `unsupported` (the send button uses `data-send-intent`) |
| Transcript | `think`, `wait`, `wake`, `copy`, `copied`; timeline `previous-turn`, `latest`, `next-turn` (step icons use the `is-<tone>` classes) |
| Explorer and files | nodes `folder`, `folder-open`, `folder-link`, `archive`, `image`, `code`, `file`; header `new-file`, `filter`, `collapse-folders`, `refresh`, `more`, `upload`, `delete`, `expand-viewer`, `collapse-explorer`; rows `copy-path`, `copy-absolute-path`, `more`, `download`, `rename`, `delete`, `properties`; tabs `code`, `close`, `unsaved`; preview `back`, `forward`, `source`, `preview`, `edit`, `save`, `close`, `more`, `expand-explorer`, `collapse-viewer` |
| Outer pages | navigation `menu`, `close`, `devices`, `settings`, `help`; workspaces `thread-map`, `import`, `add`, `refresh`, `pin`, `more`, `view-path`, `rename`, `delete` |
| Dialogs | `close` on every dialog's close button |

A pack replaces a glyph like this; the lucide paths inside stay in the markup:

```css
:theme svg[data-icon='back'] { background: currentColor; mask: var(--my-back) center / contain no-repeat; }
:theme svg[data-icon='back'] > * { display: none; }
```

### Agent art

Every agent maps to one canonical key (`themeAgentKey` in the shared UI): thread
agent ids, providers and harness labels such as `claude-code` and "Claude Code"
all become `claude`; `dsh` becomes `deepseek`; the families are claude, opencode,
codex, deepseek, copilot, gemini, antigravity (`agy` too), grok, cursor, qwen and
kimi. Any other agent uses its id as a slug.

The shared UI ships a built-in 32×32 SVG tile set (`src/assets/agents/*.svg`,
compiled to `src/styles/agent-art.css` via `src/assets/agents/generate.mjs`) for
all eleven canonical families plus a generic `agent` fallback. Every host of the
shared UI (Web, embedded Agent UI, native WebViews) gets these tiles
without downloading a theme pack.

The loader turns a pack's `agents` map into `--theme-agent-avatar` and
`--theme-agent-peek` rules scoped under `:root[data-theme-preset="<id>"]`
(specificity `0,3,0` on `[data-agent]` / `[data-agent="<key>"]`), while the
built-in rules use `[data-agent]` / `[data-agent='<key>']` (`0,1,0`). Avatar art
precedence is therefore independent of stylesheet load order:

1. **Pack per-agent art** (`agents.<key>.avatar`) always wins for that harness.
2. **Pack default art** (`agents.default.avatar`), when declared by the pack,
   applies to every harness the pack does not list individually. Packs with a
   distinct visual style (such as Terminal's letter tiles) declare `default` so
   unlisted harnesses keep the pack's own aesthetic instead of mixing in the
   shared tiles.
3. **Built-in shared UI tile** (`[data-agent='<key>']`, else `[data-agent]`
   generic `agent` tile) applies in hosts and screens with no pack, and for any
   unlisted harness in a pack that omits `agents.default.avatar`.
4. **Monogram fallback** on `AgentChip` applies only when `--theme-agent-avatar`
   is explicitly set to `none` (e.g. `:theme [data-agent] { --theme-agent-avatar: none; }`)
   or cannot load.

### Capability flags

Some looks need different markup, which CSS cannot add. The shared UI renders it
when the applied pack lists the flag (`useThemeFeature(flag)`):

| Flag | Effect |
| --- | --- |
| `workbench.phoneDrawerTools` | With the phone dock switched off, Home moves from the top bar into the thread drawer as **All workspaces** |
| `composer.modelAvatar` | The model chip shows the agent avatar and a menu chevron |
| `composer.richMenus` | Icon rows with descriptions in the slash toolbox and attach menu, a `/` glyph and a paperclip trigger |
| `composer.intentIcons` | A paper plane for "Send" (every theme already shows distinct Send, "Send after this turn" and "Set goal" icons) |
| `transcript.agentByline` | Each reply opens with the agent's avatar and name |
| `explorer.shortMenuLabels` | No longer needed: Explorer row-menu labels are always short, with the node name in the accessible name |
| `code.cssSyntaxPalette` | Code blocks use the CSS-variable Shiki theme (`--shiki-*`) |

## How it works

- `apps/supervisor-web/src/lib/themePacks/` holds the archive reader and writer
  (`zip.ts`), limits and paths (`limits.ts`), the manifest validator
  (`manifest.ts`), the CSS tokenizer and compiler (`cssTokenizer.ts`, `css.ts`),
  pack validation and compilation (`pack.ts`), IndexedDB storage
  (`storage.ts`, database `pockymoe-theme-packs`) and the registry (`registry.ts`).
- The Vite plugin `apps/supervisor-web/build/themePacksPlugin.ts` validates and
  compiles `themes/*` (except `themes/archive/`) at build time. It publishes `/themes/<id>.css`, the pack's
  files under `/themes/<id>/` and `/themes/index.json`, and gives the app the
  manifests through `virtual:pockymoe-theme-packs`. The dev server serves the same
  paths from the source folders and reloads when they change. Only the chosen
  pack's CSS is downloaded.
- Applying a pack fills the single `<style data-theme-pack>` that `main.tsx`
  creates before the app renders (after the host's stylesheets, before lazily
  loaded ones), then sets `data-theme-preset` and `data-theme-features` and the
  theme-color meta. Imported packs are validated and compiled again when applied.
- `pinTheme(id)` shows one theme while a screen is mounted and returns a
  function that restores the choice; applying a pin of the base styles is synchronous,
  so it lands before the first paint. The relay admin console and the public
  share page use it.
- The registry's `fixedMode` is the applied pack's only mode (or null);
  `app.tsx` passes the setting through `effectiveColorMode` and gives the shells
  the pack's mode as `data-theme-mode` (their palettes key on it), and the registry sets
  `data-theme-effective` and `color-scheme` together with a single-mode pack's
  stylesheet so it never shows with the other mode's tokens.
- `main.tsx` waits for the stored pack (at most 1.5 s) before the first render.
  An unknown, missing or broken pack falls back to Studio, and to
  the base styles when Studio cannot load either; the stored choice is kept. Other tabs follow
  through `storage` events and a `BroadcastChannel`.
- A transcript export inlines the document's stylesheets with their assets, which
  include only the applied pack, and keeps its `data-theme-preset` and flags.

## Making and testing a pack

1. Export Studio or Terminal from Settings (or copy its folder in `themes/`) and change
   `id`, `name` and the styles.
2. Zip the folder's contents (or the folder) and rename it to `.pockytheme`, then
   use Import…. Errors name the file and line.
3. Check each color mode the pack lists on desktop and phone: dialogs, menus, the composer,
   code blocks, the terminal, the editor and the outer pages.

A built-in pack is a folder under `themes/` whose name equals its `id`; the build
fails when it does not validate. Tests: `apps/supervisor-web/src/lib/themePacks/*.test.ts`
(validator, archives, CSS rules, registry) and `e2e/theme-packs.spec.ts`
(export, import, apply, remove, archived, single-mode and malicious packs).
