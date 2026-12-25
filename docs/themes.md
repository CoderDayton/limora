# Themes

A theme colours the whole window: the interface, the editor and the terminals. There are 52 built in, and any file in the themes folder adds more.

## Picking one

**Settings → Themes** holds one theme for dark mode and one for light mode; **Editing** switches between the two. Any theme can serve either mode. The search finds themes by name, author, and `dark` or `light`. **Apply to** set to Terminals only keeps Limora Dark or Limora Light everywhere but in the terminals.

The accent comes from the theme until one is picked in **Settings → Appearance → Accent color**; **From theme** goes back.

| Family | Themes |
| --- | --- |
| Limora | Limora Dark, Limora Light, Midnight, Graphite, Dusk, Ember, Tide, Grove, Neon, Paper, Frost, Blossom, High Contrast Dark, High Contrast Light |
| Tokyo Night | Tokyo Night, Tokyo Night Storm, Tokyo Night Moon, Tokyo Night Day |
| Catppuccin | Catppuccin Mocha, Catppuccin Macchiato, Catppuccin Frappé, Catppuccin Latte |
| Gruvbox | Gruvbox, Gruvbox Light |
| Rosé Pine | Rosé Pine, Rosé Pine Moon, Rosé Pine Dawn |
| Kanagawa | Kanagawa Wave, Kanagawa Dragon, Kanagawa Lotus |
| Nord | Nord, Nord Light |
| Solarized | Solarized Dark, Solarized Light |
| Everforest | Everforest Dark, Everforest Light |
| One | One Dark, One Light |
| GitHub | GitHub Dark, GitHub Light |
| Ayu | Ayu Dark, Ayu Mirage, Ayu Light |
| Night Owl | Night Owl, Light Owl |
| Flexoki | Flexoki Dark, Flexoki Light |
| Iceberg | Iceberg Dark, Iceberg Light |
| Others | Dracula, Monokai Pro, Vesper |

## Making one

**Settings → Themes → New theme** copies the picked theme to a new file, picks it and opens it in the editor. Each save repaints the window.

Themes live in `themes` beside `settings.json` (default `~/.config/limora/themes`); **Themes folder** opens it. Files added, changed or removed there show at once. One that does not load is listed under the themes with the reason; if it loaded before, its last colours stay until it loads again or Limora restarts.

A theme needs only what sets it apart:

```jsonc
{
  "name": "Night shift",
  "background": "#10131a",
  "foreground": "#d5dae6",
  "accent": "#ffb454"
}
```

Or it changes a few colours of another:

```jsonc
{
  "name": "Warm Nord",
  "extends": "Nord",
  "accent": "#d08770",
  "syntax": { "keyword": "#d08770" }
}
```

## The file

JSON; comments and trailing commas are allowed. Colours are `#rrggbb` or `#rgb`. A key or colour that is not known keeps the file from loading. A name already taken gets a number, as in `Nord (2)`.

| Key | What it sets | Left out |
| --- | --- | --- |
| `name` | The name on the card | The file's name |
| `author` | Who made it; search finds it | Empty |
| `extends` | The theme to start from, by its full name as in the table above | None |
| `background`, `foreground` | The terminal's background and text, and what the other colours start from | Limora's own |
| `accent` | Focus rings, selection, the active session | The terminal's blue |
| `cursor` | The terminal cursor | `foreground` |
| `selection` | Selected text in the terminal | `ui.selection` |
| `ansi` | The terminal's 16 colours: a list of 8 or 16, or by name (`red`, `bright_red`) | Limora's own; bright ones from the normal ones |
| `ui` | Single interface colours | Worked out from the colours above |
| `syntax` | Single editor colours | Worked out from `ansi` |

A theme is light when its background is lighter than its text.

Colours that are worked out are moved until they read on the surfaces they sit on. Colours a file names are used as they are. With `extends`, a new `background` works the interface colours out again instead of taking the base's.

`ui`:

| Key | Where it shows |
| --- | --- |
| `sidebar`, `window` | The sidebar, and the window behind everything |
| `panel` | The editor, diffs, the side panel and dialogs |
| `backdrop` | The active tab, and what is behind a pane and a settings card |
| `raised` | Cards, buttons and fields |
| `menu`, `menu_card`, `menu_hover`, `menu_press` | Menus and dialogs, and their rows |
| `border` | Lines and outlines |
| `selection` | Selected rows and text |
| `text`, `text_secondary`, `text_muted`, `text_faint` | Text, from strongest to weakest |
| `accent` | The same as the top-level `accent`, for the interface only |
| `highlight` | What waits on someone, such as a review |
| `success`, `warning`, `info`, `danger` | States |

`syntax`: `comment`, `string`, `number`, `keyword`, `function`, `type`, `constant`.

One file can hold a family, where each theme needs a `name` and only `author` may sit beside the list:

```jsonc
{
  "author": "You",
  "themes": [
    { "name": "Shift Dark", "background": "#10131a", "foreground": "#d5dae6" },
    { "name": "Shift Light", "background": "#f7f8fb", "foreground": "#2a2f3a" }
  ]
}
```

## Importing

**Import** reads a theme made for another program, keeps it in the themes folder and picks it for the mode being edited: VS Code, Ghostty, kitty, Alacritty, Windows Terminal, Warp and base16. Such a file also works when put in the folder as it is, if it ends in `.json`, `.jsonc`, `.yaml`, `.yml`, `.conf`, `.toml` or `.theme`, or has no extension, as Ghostty's own themes do. Hidden files are skipped.

Schemes that an earlier version saved in `schemes.json` are still listed. A theme file with the same name takes their place.

## Limits

1 MB a file, 256 files, 64 themes in one file, 8 steps of `extends`.
