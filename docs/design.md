# Design

The app and the website share one look: a glowing night sky, bold rounded shapes, and a kestrel's wing. No screen may
feel empty, even when it has nothing to show yet.

## Two colors

| Name | Color | For |
|---|---|---|
| **Ember**, primary | `#FF6A3D` | The main button, and the start of every gradient |
| **Volt**, secondary | `#4A5CFF` | Switches that are on, and the end of every gradient |

They are close to a split-complementary pair: warm against cool, which gives strong contrast without the harshness of
exact opposites. A kestrel's russet back and slate-blue wings have the same contrast.

Mixing opposites directly gives gray. Gradients instead go around the color wheel through pink and violet, at even
strength:

`#FF6A3D` → `#FE3F80` → `#DA3AC4` → `#9F49F2` → `#4A5CFF`

These steps are for gradients and pictures only, never colors of their own.

| Neutral | Color | For |
|---|---|---|
| Night | `#0E0B24` | Background, and text on Ember |
| Chalk | `#F4F4FF` | Text |
| Haze | `#C6C5DD` | Text that matters less |

Text on Ember is Night (6.7:1, white would only reach 2.9:1). Text on Volt is white (4.9:1). What is selected has Chalk text on a
deeper gradient, `#C93A16` → `#BE2472` (at least 4.6:1), because no text reads well on the bright one.

## Type

**Unbounded** for headings and names, extra bold. It is wide, so keep headings to a few words. **Figtree** for everything
else, regular and semibold. Both are under the SIL Open Font License.

## Shapes and pictures

- The glow fills the window behind everything. Text sits on it directly or on a dark see-through card.
- Compact: borders are 1 px, buttons 28 or 36 px high, text fields 36 px. In the app, cards have 16 px corners and 14 px
  padding, and text is 14 px, or 13 px where it matters less. On the website, both are a little larger.
- Buttons are pills. Things that belong together stay in one row.
- Windows on Hyprland have no minimize, maximize or close button. People there use the keyboard for that.
- Cards next to each other fill their rows. Leave no holes between cards of different heights, nor large ones inside a card:
  a card with one line gets a row of its own.
- An empty screen gets a large picture and one line that says what will be there.
- Every picture is drawn by `website/scripts/artwork.js`. Change it and run `just artwork`, which writes them for the app,
  the website and the emails. The app gets each one in several sizes, because GPUI skips pixels when it shrinks a picture a
  lot, which makes edges jagged. Show them with `Picture::show`, never with `img` alone.

## Emails

They use the same colors, but on solid backgrounds: mail programs drop see-through ones. The card is `#181433`, Night as it
looks behind glass. The name is part of the banner picture, because mail programs don't load our fonts. Every message also
has a text version, made from the same words. The layout is `apps/server/src/util/mail.html`, the words are in `mail.rs`
next to it. Look at all of them with `just mail-preview`.

## In code

The app's colors are in `apps/desktop/src/theme.rs`, the website's in `website/src/style.css`. Change both together.
