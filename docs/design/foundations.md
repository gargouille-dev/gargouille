# Foundations

Part of the [design system](../design.md): tokens, text, fonts, theme, colours and motion.

Every size comes from `gargouille_ui::tokens`. Tokens are written in pixels at the base font size
and stored in rems, so the whole interface scales with the base.

| Token | Values (pixels at the base) | Use |
|---|---|---|
| Base font size | 14 | The rem: the theme's font size, every window's rem |
| `Space` | `Xxs` 2, `Xs` 4, `Sm` 8, `Md` 12, `Lg` 16, `Xl` 24, `Xxl` 32 | Padding, gaps, margins: `.p(Space::Lg).gap(Space::Sm)` |
| `Typography` | `Xs` 11/16, `Sm` 12/16, `Md` 14/20, `Lg` 16/24, `Xl` 20/28, `Mono` 13/20 (size/line height) | `.typography(Typography::Md)`; the weight is set where the text is used (below) |
| `Radius` | `Sm` 3, `Md` 4, `Lg` 8, `Xl` 10, `Full` | `Sm` inside controls, `Md` controls, `Lg` cards, popovers and menus, `Xl` islands and dialogs, `Full` pills and circles only; `inside_border` for what fills a bordered surface up to its corners |
| `Width` | `Sidebar` 240, `Side` 320 (the list beside the rail), `Margin` 400, `ListPane` 420, `Dialog` 480, `Sheet` 560, `Reading` 760 (about 80 characters a line), `Page` 1100 (a page of rows: settings, a form), `RowTitle` 360, `RowSummary` 200 and `RowBrief` 120 (the narrowest a row's lines, and the agent's headline on it, get before its facts give way), `PlanBar` 160 (a plan's bar at a row's end) | Regions of the window, dialogs and sheets; a row's narrowest |
| `large_dialog` | 1200 by 960, always 40 clear of the window's edges | The size of a `LargeDialog` in its window |
| `ScrollbarWidth` | `Rest` 4, `Hover` 8, `Reach` 8 | A list's scrollbar, over its rows' end: its thumb at rest, under the pointer, where the pointer catches it (the room a list's rows keep clear at their end) |
| `ControlSize` | `Sm`, `Md`, `Lg` | A control's text, icon, padding and hit target together |
| `Tone` | `Default`, `Muted`, `Primary`, `Success`, `Warning`, `Danger`, `Info`, `Done` (merged, the colour of a merged change) | What a colour says, the same on an icon (`IconTone`), a word or a mark: a theme role; a word takes `text_color` (the accent as the link's colour, which reads as small text) |
| `Density` | `Compact` (default), `Comfortable` | The controls' default `ControlSize` (`Md`, `Lg`) and row heights: `OneLine` 28 or 32, `TwoLines` 44 or 52 |

Text, by use:

| Use | Step | Weight |
|---|---|---|
| Body text | `Md` | normal |
| Secondary text: who, when, where from (`Label::secondary`) | `Sm` | normal, muted foreground |
| A label above a field, a column header | `Sm` | medium |
| A section title | `Md` | semibold |
| A panel or dialog title | `Lg` | semibold |
| A page title | `Xl` | semibold |
| Identifiers, shortcuts, code | `Mono`, in the user's code font: `Label::code(text)`, `.code_font(cx)` | normal |

The fonts are bundled, so no system font changes how it looks: Inter Regular, Medium and SemiBold,
JetBrains Mono, and Gargouille Emoji, a subset of Noto Color Emoji for reactions
(`crates/ui/assets/fonts`, SIL Open Font License). The code font is the user's choice
(`theme::set_code_font`, any installed monospace family: `theme::monospace_families`), JetBrains
Mono by default. On macOS, Core Text refuses a font of colour
bitmaps only, so reactions there are in the system's Apple Color Emoji.

The user sets the theme and the text size, and the kit carries them to every window:
`theme::set_mode(ThemeMode, cx)` switches light or dark (`theme::ThemeMode`, re-exported so the
app never names gpui-kit's theme types). `theme::set_text_size` scales body text from 12 to 18 px, and every
token with it, since tokens are rems (`theme::text_size` reads it back). Both survive a theme
change, as the code font does.

The look is JetBrains' Islands: the window is a canvas, and each region of it (the list, an
item, a dock) is an `Island` on it, rounded (`Radius::Xl`), without a border, `Space::Xs` from
the next. The status bar and the window's own toolbars sit on the canvas, without borders. The
colours are the Islands Dark and Light themes' (intellij-community, Apache-2.0): a canvas lighter
than the islands in dark, darker in light; selection and the chosen tab in a tinted blue; one
accent blue. `gargouille_ui::theme` sets them on gpui-kit's theme roles, and keeps the canvas and
island colours gpui-kit has no role for (`ActiveSurfaces`), with the tint of what was pointed at.

Colours are the theme's roles, in background and foreground pairs (`primary`,
`primary_foreground`; `muted`, `muted_foreground`; …). A colour Gargouille adds is a theme role
too, never a literal. The app reads the roles it draws with itself (a status line, a failure's
text) through `ActiveColors` (`cx.colors().danger`), never gpui-kit's `ActiveTheme`. Shadows only for what floats above the window: popovers, menus,
notifications, dialogs, sheets.

Motion follows the system's reduced-motion setting by default: `gpui_kit::init` reads it on
macOS (`NSWorkspace.accessibilityDisplayShouldReduceMotion`) and Windows
(`SPI_GETCLIENTAREAANIMATION`) when the app starts, and on Linux follows the XDG portal's
`org.freedesktop.appearance` `reduced-motion` live. The user's choice over it is
`theme::set_reduce_motion_preference` (`ReduceMotionPreference::System`, `Reduce`, `Allow`,
re-exported from gpui-kit's Base): `System` follows the desktop again, the others override it even
when the value is the same. `theme::apply_system_reduce_motion` reads the system's setting again,
for a desktop whose changes the app isn't told of live. What moves reads `cx.reduce_motion()`; `cx.set_reduce_motion` is for
tests, as a direct call cannot tell a choice equal to the system's from the system's. Every
animation reads it: gpui's animation element (a `Spinner` and the marker of a row with work
running, a `Skeleton`'s shimmer, a menu or a select opening, a `Sheet`, a `Dialog`, a
`Notification`, a tooltip), Base's springs and transitions, and scroll bounce. With it on, each
shows its end state from its first frame and asks for no other: a spinner holds still, named as
when it turns. The one exception is a text caret's blink, which follows the theme's
`cursor_blink`. A `Highlight`'s tint, which ends in nothing, shows as long without motion, then
goes in one step. The kit adds no motion of its own: a new animation goes through gpui's element
too. The `-moving` stories are drawn with motion on (`stories::moving`), beside their still
twins.
