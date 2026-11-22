// Turns sheets of tiles into GameTank colour data, as C source.
//
//   tile_palettes <output folder> <config.toml>...
//
// Each config (graphics.md has examples) names the source image, and is one of two kinds:
//   palettes   The image is one row of tiles, drawn in shades. The config names the tiles (left
//              to right), the shade of each colour the image uses, and the palettes. Each
//              palette gives every shade a hue (and can make the whole palette lighter or
//              darker), so one drawing becomes as many colour versions as there are palettes.
//   exact      The config names only the image, which is already in the GameTank's own colours:
//              any layout, any mix of hues. It's converted as it is.
//
// The config's file name is its name: tiles.toml makes tiles.h and tiles.c. The image is a file
// in the config's folder, so a build knows what to rebuild from: the config and the images
// beside it.
//
// It writes, into the output folder (only files whose contents changed, so a build doesn't see
// new timestamps):
//   <name>.h, <name>.c     the sheet as a C array of colour bytes, laid out as it would be in
//                          graphics RAM (0 is transparent): one row of tiles per palette, or the
//                          image as it is
//   <name>_preview.png     the sheet as the GameTank shows it, enlarged, to check the colours
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;

mod gametank_palette;

const HUE_COUNT: u8 = 8;
const SATURATION_COUNT: u8 = 4;
const LUMINANCE_COUNT: u8 = 8;
const TRANSPARENT_BYTE: u8 = 0;
const TRANSPARENT_KEYWORD: &str = "transparent";
// The header's own names, after its <NAME>_ prefix (the include guard, the sizes, the X/Y macros
// and the load macro): a tile can't have one of these names, or start with "palette_".
const RESERVED_TILE_NAMES: [&str; 8] =
    ["h", "x", "y", "sheet_width", "sheet_height", "sheet_load", "tile_width", "tile_height"];
const PREVIEW_SCALE: u32 = 8;
// The preview's transparent pixels: a magenta no GameTank colour shows as, to tell them apart.
const PREVIEW_TRANSPARENT: [u8; 3] = [255, 0, 255];

// A config as its file has it. Everything after the image goes together: all of it for a sheet
// of palettes, none of it for an image that's already in GameTank colours.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfigFile {
    image: String,
    tile_width: Option<u32>,
    tile_height: Option<u32>,
    tiles: Option<Vec<String>>,
    // The image's colours ("#rrggbb"), each a shade or "transparent".
    colors: Option<BTreeMap<String, ColorConfig>>,
    palettes: Option<Vec<PaletteConfig>>,
}

struct Config {
    // The config's file name, without .toml.
    name: String,
    image: String,
    kind: Kind,
}

enum Kind {
    Palettes(Tiles),
    Exact,
}

// A row of tiles in shades, and the palettes to colour it with.
struct Tiles {
    tile_width: u32,
    tile_height: u32,
    names: Vec<String>,
    // The image's colours, each a shade or transparent.
    colors: BTreeMap<[u8; 3], Pixel>,
    palettes: Vec<PaletteConfig>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ColorConfig {
    Keyword(String),
    Shade(Shade),
}

#[derive(Deserialize, Clone, Copy)]
#[serde(deny_unknown_fields)]
struct Shade {
    saturation: u8,
    luminance: u8,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PaletteConfig {
    name: String,
    hue: u8,
    // Added to every shade's luminance.
    #[serde(default)]
    luminance: i8,
}

// A source pixel of a sheet of palettes: None is transparent.
type Pixel = Option<Shade>;

// The source image: each pixel's colour, None where it's fully transparent.
struct Image {
    width: u32,
    height: u32,
    pixels: Vec<Option<[u8; 3]>>,
}

// A source image of tiles, as shades.
struct ShadeSheet {
    width: u32,
    height: u32,
    pixels: Vec<Pixel>,
}

// The output: colour bytes, TRANSPARENT_BYTE where transparent (no shade comes out as it).
struct ColorSheet {
    width: u32,
    height: u32,
    bytes: Vec<u8>,
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().collect();
    if arguments.len() < 3 {
        eprintln!("usage: tile_palettes <output folder> <config.toml>...");
        return ExitCode::FAILURE;
    }
    let output_folder = Path::new(&arguments[1]);
    // Each config's name names its output files, so two with the same name (in different
    // folders) would overwrite each other.
    let mut names_by_config: Vec<(String, String)> = Vec::new();
    for config_argument in &arguments[2..] {
        let result = run(Path::new(config_argument), output_folder).and_then(|name| {
            match names_by_config.iter().find(|(existing, _)| *existing == name) {
                Some((_, other)) => Err(format!("its name \"{}\" is also {}'s", name, other)),
                None => Ok(name),
            }
        });
        match result {
            Ok(name) => names_by_config.push((name, config_argument.clone())),
            Err(message) => {
                eprintln!("tile_palettes: {}: {}", config_argument, message);
                return ExitCode::FAILURE;
            }
        }
    }
    ExitCode::SUCCESS
}

// Returns the config's name.
fn run(config_path: &Path, output_folder: &Path) -> Result<String, String> {
    let config_text = fs::read_to_string(config_path).map_err(|error| error.to_string())?;
    let file: ConfigFile = toml::from_str(&config_text).map_err(|error| error.to_string())?;
    let name = config_path.file_stem().and_then(|stem| stem.to_str())
        .ok_or_else(|| "the config's file name isn't text".to_string())?.to_string();
    let config = read_config(file, name)?;
    validate(&config)?;

    let image_path = config_path.parent().unwrap_or(Path::new(".")).join(&config.image);
    let image_error = |error: String| format!("{}: {}", image_path.display(), error);
    let image = read_image(&image_path).map_err(image_error)?;
    let sheet = match &config.kind {
        Kind::Palettes(tiles) => build_sheet(&read_shades(&image, tiles).map_err(image_error)?, tiles)?,
        Kind::Exact => exact_sheet(&image).map_err(image_error)?,
    };

    fs::create_dir_all(output_folder)
        .map_err(|error| format!("can't create {}: {}", output_folder.display(), error))?;
    let header_name = format!("{}.h", config.name);
    write_if_changed(&output_folder.join(&header_name), header_source(&config, &sheet).as_bytes())?;
    write_if_changed(&output_folder.join(format!("{}.c", config.name)),
        data_source(&config, &sheet, &header_name).as_bytes())?;
    write_if_changed(&output_folder.join(format!("{}_preview.png", config.name)), &preview_png(&sheet)?)?;
    Ok(config.name)
}

fn read_config(file: ConfigFile, name: String) -> Result<Config, String> {
    let kind = match (file.tile_width, file.tile_height, file.tiles, file.colors, file.palettes) {
        (Some(tile_width), Some(tile_height), Some(names), Some(colors), Some(palettes)) => {
            Kind::Palettes(Tiles { tile_width, tile_height, names, colors: parse_colors(&colors)?, palettes })
        }
        (None, None, None, None, None) => Kind::Exact,
        _ => return Err("tile_width, tile_height, tiles, [colors] and [[palettes]] go together: give all of \
            them, or none of them for an image that's already in GameTank colours".to_string()),
    };
    Ok(Config { name, image: file.image, kind })
}

fn validate(config: &Config) -> Result<(), String> {
    validate_identifier("config file name", &config.name)?;
    let mut image_components = Path::new(&config.image).components();
    if !matches!((image_components.next(), image_components.next()), (Some(Component::Normal(_)), None)) {
        return Err(format!("image \"{}\" must be a file in the config's folder", config.image));
    }
    match &config.kind {
        Kind::Palettes(tiles) => validate_tiles(&config.name, tiles),
        Kind::Exact => Ok(()),
    }
}

fn validate_tiles(config_name: &str, tiles: &Tiles) -> Result<(), String> {
    if tiles.tile_width == 0 || tiles.tile_height == 0 {
        return Err("tile_width and tile_height must be above 0".to_string());
    }
    if tiles.names.is_empty() {
        return Err("no tiles".to_string());
    }
    if tiles.palettes.is_empty() {
        return Err("no palettes".to_string());
    }
    for tile in &tiles.names {
        validate_identifier("tile", tile)?;
    }
    for palette in &tiles.palettes {
        validate_identifier("palette", &palette.name)?;
        if palette.hue >= HUE_COUNT {
            return Err(format!("palette {}: hue {} isn't 0-{}", palette.name, palette.hue, HUE_COUNT - 1));
        }
    }
    for tile in &tiles.names {
        if RESERVED_TILE_NAMES.contains(&tile.as_str()) || tile.starts_with("palette_") {
            return Err(format!("tile name \"{}\" would collide with a generated name ({}_{})", tile,
                config_name.to_uppercase(), tile.to_uppercase()));
        }
    }
    for palette in &tiles.palettes {
        if palette.name == "count" {
            return Err(format!("palette name \"count\" would collide with {}_PALETTE_COUNT", config_name.to_uppercase()));
        }
    }
    validate_unique("tile", &tiles.names)?;
    validate_unique("palette", &tiles.palettes.iter().map(|palette| palette.name.clone()).collect::<Vec<_>>())?;
    Ok(())
}

// Names become C identifiers.
fn validate_identifier(kind: &str, name: &str) -> Result<(), String> {
    let mut characters = name.chars();
    let starts_with_letter = characters.next().is_some_and(|first| first.is_ascii_lowercase());
    if !starts_with_letter || !characters.all(|character| character.is_ascii_lowercase()
        || character.is_ascii_digit() || character == '_') {
        return Err(format!("{} name \"{}\" must be lower case letters, digits and _, starting with a letter",
            kind, name));
    }
    Ok(())
}

fn validate_unique(kind: &str, names: &[String]) -> Result<(), String> {
    for (index, name) in names.iter().enumerate() {
        if names[..index].contains(name) {
            return Err(format!("{} \"{}\" is listed twice", kind, name));
        }
    }
    Ok(())
}

fn parse_colors(color_configs: &BTreeMap<String, ColorConfig>) -> Result<BTreeMap<[u8; 3], Pixel>, String> {
    let mut colors = BTreeMap::new();
    for (key, color) in color_configs {
        let rgb = parse_hex_color(key)?;
        let pixel = match color {
            ColorConfig::Keyword(keyword) if keyword == TRANSPARENT_KEYWORD => None,
            ColorConfig::Keyword(keyword) => {
                return Err(format!("colour {}: \"{}\" isn't \"{}\" or a shade", key, keyword, TRANSPARENT_KEYWORD));
            }
            ColorConfig::Shade(shade) => {
                if shade.saturation >= SATURATION_COUNT || shade.luminance >= LUMINANCE_COUNT {
                    return Err(format!("colour {}: saturation must be 0-{} and luminance 0-{}", key,
                        SATURATION_COUNT - 1, LUMINANCE_COUNT - 1));
                }
                Some(*shade)
            }
        };
        if colors.insert(rgb, pixel).is_some() {
            return Err(format!("colour {} is listed twice", key));
        }
    }
    Ok(colors)
}

fn parse_hex_color(text: &str) -> Result<[u8; 3], String> {
    let invalid = || format!("colour \"{}\" isn't #rrggbb", text);
    let digits = text.strip_prefix('#').ok_or_else(invalid)?;
    if digits.len() != 6 || !digits.chars().all(|character| character.is_ascii_hexdigit()) {
        return Err(invalid());
    }
    let channel = |index: usize| u8::from_str_radix(&digits[index * 2..index * 2 + 2], 16).map_err(|_| invalid());
    Ok([channel(0)?, channel(1)?, channel(2)?])
}

fn hex_color(rgb: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2])
}

// The image's pixels: each is fully transparent or fully opaque.
fn read_image(path: &Path) -> Result<Image, String> {
    let file = fs::File::open(path).map_err(|error| error.to_string())?;
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|error| error.to_string())?;
    let mut buffer = vec![0; reader.output_buffer_size()];
    let frame = reader.next_frame(&mut buffer).map_err(|error| error.to_string())?;
    let channels = match frame.color_type {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Indexed => return Err("still indexed after expanding".to_string()),
    };

    let mut pixels = Vec::with_capacity((frame.width * frame.height) as usize);
    for y in 0..frame.height {
        let row = &buffer[y as usize * frame.line_size..];
        for x in 0..frame.width {
            let samples = &row[x as usize * channels..(x as usize + 1) * channels];
            let (rgb, alpha) = match channels {
                1 => ([samples[0]; 3], 255),
                2 => ([samples[0]; 3], samples[1]),
                3 => ([samples[0], samples[1], samples[2]], 255),
                _ => ([samples[0], samples[1], samples[2]], samples[3]),
            };
            pixels.push(match alpha {
                0 => None,
                255 => Some(rgb),
                _ => return Err(format!("pixel {},{} is partly transparent", x, y)),
            });
        }
    }
    Ok(Image { width: frame.width, height: frame.height, pixels })
}

// The image as shades: it must be the tiles in a row, and every colour in it one of the config's.
fn read_shades(image: &Image, tiles: &Tiles) -> Result<ShadeSheet, String> {
    let expected_width = tiles.tile_width * tiles.names.len() as u32;
    if image.width != expected_width || image.height != tiles.tile_height {
        return Err(format!("is {}x{}, but {} tiles of {}x{} in a row make {}x{}", image.width, image.height,
            tiles.names.len(), tiles.tile_width, tiles.tile_height, expected_width, tiles.tile_height));
    }

    let mut pixels = Vec::with_capacity(image.pixels.len());
    for (index, pixel) in image.pixels.iter().enumerate() {
        pixels.push(match pixel {
            None => None,
            Some(rgb) => *tiles.colors.get(rgb).ok_or_else(|| format!("pixel {},{} is {}, which isn't in [colors]",
                index as u32 % image.width, index as u32 / image.width, hex_color(*rgb)))?,
        });
    }
    Ok(ShadeSheet { width: image.width, height: image.height, pixels })
}

// The output sheet: one row of tiles per palette, in colour bytes.
fn build_sheet(source: &ShadeSheet, tiles: &Tiles) -> Result<ColorSheet, String> {
    let mut bytes = Vec::with_capacity(source.pixels.len() * tiles.palettes.len());
    for palette in &tiles.palettes {
        for pixel in &source.pixels {
            bytes.push(match pixel {
                None => TRANSPARENT_BYTE,
                Some(shade) => color_byte(*shade, palette)?,
            });
        }
    }
    Ok(ColorSheet { width: source.width, height: source.height * tiles.palettes.len() as u32, bytes })
}

fn color_byte(shade: Shade, palette: &PaletteConfig) -> Result<u8, String> {
    let luminance = shade.luminance as i16 + palette.luminance as i16;
    if luminance < 0 || luminance >= LUMINANCE_COUNT as i16 {
        return Err(format!("palette {}: luminance {} plus {} is outside 0-{}", palette.name, shade.luminance,
            palette.luminance, LUMINANCE_COUNT - 1));
    }
    let byte = (palette.hue << 5) | (shade.saturation << 3) | luminance as u8;
    if byte == TRANSPARENT_BYTE {
        return Err(format!("palette {}: a colour comes out as byte 0, which the blitter draws as transparent",
            palette.name));
    }
    Ok(byte)
}

// The colour bytes that can be drawn, with the RGB each shows as.
fn drawable_colors() -> impl Iterator<Item = (u8, [u8; 3])> {
    (TRANSPARENT_BYTE + 1..=u8::MAX).map(|byte| (byte, gametank_palette::CAPTURE[byte as usize]))
}

// The output sheet of an image that's already in GameTank colours: the image, in colour bytes.
fn exact_sheet(image: &Image) -> Result<ColorSheet, String> {
    // The greys repeat from hue to hue, so several bytes show as the same colour: the lowest
    // stands for them all.
    let mut bytes_by_color: BTreeMap<[u8; 3], u8> = BTreeMap::new();
    for (byte, rgb) in drawable_colors() {
        bytes_by_color.entry(rgb).or_insert(byte);
    }

    let mut bytes = Vec::with_capacity(image.pixels.len());
    for (index, pixel) in image.pixels.iter().enumerate() {
        bytes.push(match pixel {
            None => TRANSPARENT_BYTE,
            Some(rgb) => *bytes_by_color.get(rgb).ok_or_else(|| format!(
                "pixel {},{} is {}, which isn't a GameTank colour (the nearest is {}): an image without palettes \
                must be drawn in them exactly", index as u32 % image.width, index as u32 / image.width,
                hex_color(*rgb), hex_color(nearest_color(*rgb))))?,
        });
    }
    Ok(ColorSheet { width: image.width, height: image.height, bytes })
}

fn nearest_color(rgb: [u8; 3]) -> [u8; 3] {
    let distance = |other: [u8; 3]| -> i32 {
        (0..3).map(|channel| (rgb[channel] as i32 - other[channel] as i32).pow(2)).sum()
    };
    drawable_colors().map(|(_, color)| color).min_by_key(|color| distance(*color))
        .expect("there are colours other than the transparent one")
}

fn header_source(config: &Config, sheet: &ColorSheet) -> String {
    let prefix = config.name.to_uppercase();
    let mut text = String::new();
    text += &format!("// Generated by tools/tile_palettes from {}: don't edit.\n", config.image);
    text += &format!("#ifndef {}_H\n#define {}_H\n\n", prefix, prefix);
    text += "#include \"gametank.h\"\n\n";
    match &config.kind {
        Kind::Palettes(tiles) => {
            text += "// The sheet: GameTank colour bytes, a row at a time, 0 transparent. Each palette is a row of\n";
            text += "// tiles, in the order below.\n";
            text += &format!("#define {}_SHEET_WIDTH {}\n", prefix, sheet.width);
            text += &format!("#define {}_SHEET_HEIGHT {}\n", prefix, sheet.height);
            text += &format!("#define {}_TILE_WIDTH {}\n", prefix, tiles.tile_width);
            text += &format!("#define {}_TILE_HEIGHT {}\n\n", prefix, tiles.tile_height);
            text += "enum {\n";
            for (index, tile) in tiles.names.iter().enumerate() {
                text += &format!("    {}_{} = {},\n", prefix, tile.to_uppercase(), index);
            }
            text += "};\n\nenum {\n";
            for (index, palette) in tiles.palettes.iter().enumerate() {
                text += &format!("    {}_PALETTE_{} = {},\n", prefix, palette.name.to_uppercase(), index);
            }
            text += &format!("    {}_PALETTE_COUNT = {},\n}};\n\n", prefix, tiles.palettes.len());
            text += "// Where a tile's top left corner is in the sheet.\n";
            text += &format!("#define {}_X(tile) ((tile) * {}_TILE_WIDTH)\n", prefix, prefix);
            text += &format!("#define {}_Y(palette) ((palette) * {}_TILE_HEIGHT)\n\n", prefix, prefix);
        }
        Kind::Exact => {
            text += "// The sheet: GameTank colour bytes, a row at a time, 0 transparent, laid out as the image is.\n";
            text += &format!("#define {}_SHEET_WIDTH {}\n", prefix, sheet.width);
            text += &format!("#define {}_SHEET_HEIGHT {}\n\n", prefix, sheet.height);
        }
    }
    text += &format!("extern const unsigned char {}_sheet[{}_SHEET_WIDTH * {}_SHEET_HEIGHT];\n\n", config.name,
        prefix, prefix);
    text += "// Loads the sheet into graphics RAM with its top left corner at gram_x, gram_y, which must be\n";
    text += "// constants: GT_SPRITE_SHEET_LOAD checks it fits at compile time.\n";
    text += &format!("#define {}_SHEET_LOAD(gram_x, gram_y) \\\n", prefix);
    text += &format!("    GT_SPRITE_SHEET_LOAD({}_sheet, (gram_x), (gram_y), {}_SHEET_WIDTH, {}_SHEET_HEIGHT)\n\n",
        config.name, prefix, prefix);
    text += "#endif\n";
    text
}

fn data_source(config: &Config, sheet: &ColorSheet, header_name: &str) -> String {
    let prefix = config.name.to_uppercase();
    let mut text = String::new();
    text += &format!("// Generated by tools/tile_palettes from {}: don't edit.\n", config.image);
    text += &format!("#include \"{}\"\n\n", header_name);
    text += &format!("const unsigned char {}_sheet[{}_SHEET_WIDTH * {}_SHEET_HEIGHT] = {{\n", config.name, prefix,
        prefix);
    for (row_index, row) in sheet.bytes.chunks(sheet.width as usize).enumerate() {
        if let Kind::Palettes(tiles) = &config.kind {
            if row_index as u32 % tiles.tile_height == 0 {
                let palette = &tiles.palettes[(row_index as u32 / tiles.tile_height) as usize];
                text += &format!("    // {}\n", palette.name);
            }
        }
        let bytes: Vec<String> = row.iter().map(|byte| format!("0x{:02x}", byte)).collect();
        text += &format!("    {},\n", bytes.join(", "));
    }
    text += "};\n";
    text
}

fn preview_png(sheet: &ColorSheet) -> Result<Vec<u8>, String> {
    let width = sheet.width * PREVIEW_SCALE;
    let height = sheet.height * PREVIEW_SCALE;
    let mut rgb = Vec::with_capacity((width * height * 3) as usize);
    for y in 0..height {
        for x in 0..width {
            let byte = sheet.bytes[((y / PREVIEW_SCALE) * sheet.width + x / PREVIEW_SCALE) as usize];
            rgb.extend_from_slice(&match byte {
                TRANSPARENT_BYTE => PREVIEW_TRANSPARENT,
                _ => gametank_palette::CAPTURE[byte as usize],
            });
        }
    }
    let mut png_bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut png_bytes, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|error| error.to_string())?;
    writer.write_image_data(&rgb).map_err(|error| error.to_string())?;
    writer.finish().map_err(|error| error.to_string())?;
    Ok(png_bytes)
}

fn write_if_changed(path: &PathBuf, contents: &[u8]) -> Result<(), String> {
    if fs::read(path).is_ok_and(|existing| existing == contents) {
        return Ok(());
    }
    fs::write(path, contents).map_err(|error| format!("can't write {}: {}", path.display(), error))
}
