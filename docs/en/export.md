# Export and logos

[Русский](../ru/export.md) | [README](../../README.md)

`--export PATH` writes the table to a file instead of the terminal. The extension picks the format. A bare format name (`--export png`) writes to stdout, which is handy in a pipe. An unknown extension is an error with exit status 2. Earlier builds silently wrote SVG into any name, including `shot.json`; that bug is gone.

```sh
omni-fetch --export shot.png
omni-fetch --export shot.jpg --privacy
omni-fetch --export svg > shot.svg
omni-fetch --preset detailed --export detailed.html
```

## Formats

| Extension | What you get |
| --- | --- |
| `.svg` | Vector snapshot. Colours, bold, dim, italic, underline and backgrounds survive. Text stays text, so the file is small and scales. |
| `.html` | A standalone page with the same styling in spans. |
| `.png` | Raster snapshot, lossless. Written by a built-in encoder with its own deflate compressor. |
| `.jpg`, `.jpeg` | Raster snapshot, quality 92, no chroma subsampling. Coloured text stays sharper than in a typical photo JPEG. The file is larger than PNG for this kind of image, so PNG is usually the better pick. |
| `.gif` | Raster snapshot with a palette of at most 256 colours (median cut). One still frame. |
| `.bmp` | Uncompressed 24-bit bitmap. Big, but every tool on earth opens it. |
| `.ppm` | Binary PPM (P6). Trivial format, useful in scripts. |
| `.txt` | Plain text, escape sequences removed, trailing padding trimmed. |

There is no WebP or AVIF export. Both encoders are large, and bolting one on would break the one-dependency rule (`libc` only) that the rest of the program follows. PNG covers the sharing case.

Raster formats draw the table with a built-in 8x17 bitmap font, scaled to 12x24 pixel cells with 24 pixels of padding. The glyphs were rasterised from DejaVu Sans Mono by `tools/gen_export_font.py`. DejaVu fonts are distributed under the Bitstream Vera / DejaVu licence: copyright (c) 2003 by Bitstream, Inc., DejaVu changes are in the public domain, and the licence text ships with the font package. Coverage is ASCII, Latin-1, Latin Extended-A, Greek, Cyrillic, common punctuation, arrows and geometric shapes. Box-drawing, block and braille characters are drawn as shapes instead of glyphs, so logo art built from them stays crisp. A character outside the font, CJK for example, draws as a hollow box. Wide characters take two cells.

Image logos never reach an export. The export shows the ASCII logo, because a kitty or sixel escape sequence inside a PNG file would mean nothing. `--privacy` masking applies to every format, raster included.

## Custom ASCII logo

`--logo-file PATH` draws your own text art instead of the distro logo. The same setting exists in the config as `logo_file`. `--logo path/to/art.txt` also works: a value with a slash or a `.txt` suffix is treated as a file.

```sh
omni-fetch --logo-file ~/art.txt
```

```toml
logo_file = "~/art.txt"
```

The file is plain text, one row of art per line. Colour placeholders match the embedded logos: `$1` to `$7` switch colour (red, green, yellow, blue, magenta, cyan, white), `$0` resets. A line without placeholders gets the theme accent colour, or cyan without a theme. Gradients (`--gradient`) apply to custom art the same way they apply to distro art.

```
$1  /\_/\
$2 ( o.o )
$3  > ^ <
```

Raw escape sequences in the file are stripped before rendering. Downloaded art should not be able to inject OSC 8 links or window-title changes into every shell startup; colours go through the `$` placeholders instead. The file may be at most 256 KiB and 200 lines. A missing or empty file prints a warning and the distro logo is used, the run does not fail.

Custom art is never swapped for a mini variant, however big it is. On a terminal too narrow for the art plus a readable text column, a side logo is dropped and the table stands alone; `--logo-top` keeps the art above the table at any width. `logo = "none"` in the config hides a configured `logo_file`, while an explicit `--logo-file` on the command line overrides that. An image logo (`--image`) wins over custom ASCII art on a colour terminal, and the ASCII art shows in pipes and exports.

## Editor hints for the config

A JSON Schema for the config file lives in `omni-fetch.schema.json` at the repository root, and the binary prints the same schema with `--print-config-schema`. Editors that speak Taplo (VS Code with the Even Better TOML extension, Zed, Neovim with taplo) use it for completion and validation: module IDs in `modules`, theme names, value ranges, and a red squiggle on a typo instead of a silent fallback at runtime.

The generated config (`--gen-config`) starts with a schema comment, so hints work with no setup:

```toml
#:schema https://raw.githubusercontent.com/Zukioralian/omni-fetch/main/omni-fetch.schema.json
logo = "auto"
modules = ["title", "separator", "os", "kernel", "memory", "disk", "colors"]
```

One catch: the config parser accepts bare values (`logo = auto`, `modules = [title, os]`), and those still run. They are not valid TOML, though, so an editor flags the syntax before the schema gets a say. Quote strings and module IDs, as in the example above, and both the parser and the editor are happy. The schema also cannot express the `[border]` section, because `border` is already a top-level boolean in the schema; the section form (`[border] enabled = true`) works at runtime and is documented in [Configuration](configuration.md), it just gets no completion.
