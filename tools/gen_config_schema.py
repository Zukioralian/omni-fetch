#!/usr/bin/env python3
"""Regenerate omni-fetch.schema.json from the module/theme/preset
registries in the Rust sources. Run after adding a module, theme or
preset: python3 tools/gen_config_schema.py
"""
import json, re

src = open("src/modules/mod.rs").read()
modules = re.findall(r'id: "([^"]+)",\s+name: "[^"]*",\s+nerd_icon: "[^"]*",\s+'
                     r'category: ModuleCategory::\w+,\s+description: "([^"]*)"', src)
assert len(modules) == 89, len(modules)
themes = re.findall(r'Theme \{\s+name: "([^"]+)"', open("src/ui/themes.rs").read())
presets = re.findall(r'Preset \{\s+name: "([^"]+)",\s+description: "([^"]*)"',
                     open("src/presets.rs").read())
assert themes and presets

def s(desc, **kw):
    return {"type": "string", "description": desc, **kw}
def b(desc, default=None):
    d = {"type": "boolean", "description": desc}
    if default is not None: d["default"] = default
    return d
def i(desc, lo=None, hi=None, default=None):
    d = {"type": "integer", "description": desc}
    if lo is not None: d["minimum"] = lo
    if hi is not None: d["maximum"] = hi
    if default is not None: d["default"] = default
    return d
def enum(desc, values, default=None):
    d = {"type": "string", "description": desc, "enum": values}
    if default is not None: d["default"] = default
    return d

module_id = {
    "type": "string",
    "anyOf": [{"const": mid, "description": desc} for mid, desc in modules],
}
color = {
    "type": "string",
    "description": "#RRGGBB or a colour name",
    "anyOf": [
        {"pattern": "^#[0-9A-Fa-f]{6}$"},
        {"enum": ["black","red","green","yellow","blue","magenta","cyan","white",
                  "gray","grey","bright_red","bright_green","bright_yellow",
                  "bright_blue","bright_magenta","bright_cyan","bright_white"]},
    ],
}
timeout = lambda desc, default: i(desc + " (10 to 10000)", 10, 10000, default)
module_map = lambda desc: {
    "type": "object", "description": desc,
    "propertyNames": {"enum": [m for m, _ in modules] + ["custom", "command"]},
    "additionalProperties": {"type": "string"},
}

schema = {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "$id": "https://raw.githubusercontent.com/Zukioralian/omni-fetch/main/omni-fetch.schema.json",
    "title": "omni-fetch config",
    "description": "omni-fetch reads a TOML subset. Bare values (logo = auto) work at runtime, but quote strings (logo = \"auto\") so editors can validate against this schema.",
    "type": "object",
    "additionalProperties": False,
    "properties": {
        "logo": s("auto, none, mini, top, or a distro ID", default="auto",
                  examples=["auto", "none", "mini", "top", "void", "arch"]),
        "logo_file": s("Path to a custom ASCII logo text file ($1..$7 colour placeholders, $0 reset)"),
        "image": s("Path to a logo image (PNG/GIF/APNG; JPEG only on iTerm2)"),
        "image_cols": i("Image width in terminal cells", 1, 200),
        "image_rows": i("Image height in terminal cells", 1, 100),
        "image_protocol": enum("Image logo protocol",
                               ["auto","kitty","iterm2","sixel","chafa","none"], "auto"),
        "fast": b("Select the built-in minimal module set", False),
        "cache": b("Use the module data cache", True),
        "color": b("Emit colours", True),
        "privacy": b("Mask user/host, IPs, serials and home paths", False),
        "show_errors": b("Explain empty modules on stderr", False),
        "border": b("Wrap the table in a Unicode border", False),
        "preset": {"type": "string", "description": "Built-in or user preset name",
                   "anyOf": [{"const": n, "description": d} for n, d in presets] + [{"type": "string"}]},
        "description": s("User preset description shown by --list-presets"),
        "theme": s("Quoted top-level theme overrides the theme module value; put the palette in [style] instead"),
        "modules": {"type": "array", "description": "Ordered module list",
                    "items": module_id, "uniqueItems": True},
        "disk_folders": {"type": "array", "description": "Mountpoints for the disk module",
                         "items": {"type": "string"}},
        "disk_show_removable": b("Include removable filesystems in disk", True),
        "disk_show_btrfs_subvolumes": b("Include Btrfs subvolumes in disk", False),
        "gpu_hide_integrated": b("Hide integrated GPUs", False),
        "gpu_hide_discrete": b("Hide discrete GPUs", False),
        "title_fqdn": b("Show the fully qualified host name in title", False),
        "logo_padding_left": i("Spaces before the ASCII logo", 0, 64, 0),
        "logo_padding_right": i("Gap between side logo and text", 0, 64, 3),
        "logo_padding_top": i("Blank lines above the logo", 0, 64, 0),
        "logo_padding_bottom": i("Blank lines below the logo", 0, 64),
        "bar": {"type": "object", "additionalProperties": False, "properties": {
            "width": i("Bar width in cells", 0, None, 16),
            "fill": s("Filled bar string", default="■"),
            "empty": s("Empty bar string", default=" "),
            "yellow_at": i("Percent where bar_color turns yellow", 0, 100, 60),
            "red_at": i("Percent where bar_color turns red", 0, 100, 85),
            "mono": b("Draw bar_color without colours", False),
        }},
        "border_section": {"type": "object"},
        "style": {"type": "object", "additionalProperties": False, "properties": {
            "theme": enum("Built-in palette", themes),
            "separator": s("Text between label and value, up to 32 chars", default=": ", maxLength=32),
            "key_width": i("Pad labels to this width (0 = off)", 0, 64, 0),
            "key_padding_left": i("Spaces before each label", 0, 64, 0),
            "separator_color": color, "key_color": color, "title_color": color,
            "title_user_color": color, "title_at_color": color, "title_host_color": color,
            "bold_key": b("Bold row labels", True),
            "key_language": enum("Row label language", ["en","ru","auto"], "en"),
            "disable_linewrap": b("Clip long lines at the terminal edge", False),
        }},
        "keys": module_map("Custom row labels by module ID"),
        "format": module_map("Format templates by module ID. WARNING: the command entry is executed as a shell command; only use trusted configs"),
        "values": module_map("Literal replacement values by module ID"),
        "network": {"type": "object", "additionalProperties": False, "properties": {
            "weather_ip": s("Address for the weather request", default="5.9.243.187"),
            "weather_host": s("Weather host", default="wttr.in"),
            "weather_location": s("wttr.in location; empty locates by source IP", default=""),
            "weather_format": s("wttr.in format value", default="1"),
            "weather_unit": enum("Weather units", ["metric","imperial"], "metric"),
            "publicip_host": s("Primary public IP host", default="myip.opendns.com"),
            "publicip_fallback": s("Fallback public IP host", default="icanhazip.com"),
            "timeout_ms": timeout("Long network deadline in ms", 1500),
            "foreground_timeout_ms": timeout("Cold-cache foreground deadline in ms", 150),
        }},
        "command": {"type": "object", "additionalProperties": False, "properties": {
            "timeout_ms": timeout("Hard deadline for the [format] command shell command in ms", 1000),
        }},
        "media": {"type": "object", "additionalProperties": False, "properties": {
            "timeout_ms": timeout("Now-playing lookup deadline in ms (only with --media)", 250),
        }},
        "units": {"type": "object", "additionalProperties": False, "properties": {
            "binary_prefix": enum("iec = 1024-based KiB/GiB, si = 1000-based KB/GB",
                                  ["iec","si"], "iec"),
            "ndigits": i("Fraction digits for sizes", 0, 6),
            "space_before_unit": b("Space between number and unit", True),
        }},
    },
}
# [border] is a section, but `border` is also a top-level boolean.
# JSON Schema cannot express both under one key, so the section form
# is described in the docs and the boolean wins here.
del schema["properties"]["border_section"]
# Top-level module value overrides: memory = "16 GiB" and friends.
schema["patternProperties"] = {
    "^(" + "|".join(m for m, _ in modules) + ")$": {"type": "string",
        "description": "Literal value override for this module (same as [values])"}
}

with open("omni-fetch.schema.json", "w") as f:
    json.dump(schema, f, indent=2, ensure_ascii=False)
    f.write("\n")
print("modules", len(modules), "themes", themes, "presets", len(presets))
