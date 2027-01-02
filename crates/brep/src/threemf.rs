//! Deterministic writer for the basic 3MF Core format.
//!
//! The writer deliberately implements only the core model, build items, triangle meshes and
//! base materials. The ZIP container is written here as well: local headers, a central directory
//! and an end-of-directory record, with raw DEFLATE supplied by `miniz_oxide`.

use std::fmt;

/// Most objects accepted in one package.
const MAX_OBJECTS: usize = 10_000;
/// Most triangles accepted across all objects in one package.
const MAX_TRIANGLES: usize = 20_000_000;
/// ZIP 32-bit fields cannot describe a part larger than this.
const MAX_PART_SIZE: usize = u32::MAX as usize;

/// One printable object: an indexed, closed triangle mesh in millimetres, and where it is placed.
#[derive(Clone, Debug, Default)]
pub struct Object {
    pub name: String,
    /// sRGB, written as a core-spec base material; `None` writes no material.
    pub color: Option<[u8; 3]>,
    pub vertices: Vec<[f64; 3]>,
    pub triangles: Vec<[u32; 3]>,
    /// One translation per copy: each becomes an `<item>` of the build.
    pub placements: Vec<[f64; 3]>,
}

/// A mesh object used as part of a [`Group`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Member {
    /// Index into the objects written with the group.
    pub object: usize,
    pub at: [f64; 3],
}

/// One object made of components (3MF Core): a slicer keeps its parts where they are.
#[derive(Clone, Debug, Default)]
pub struct Group {
    pub name: String,
    pub members: Vec<Member>,
}

#[derive(Debug, thiserror::Error)]
pub enum ThreeMfError {
    #[error("group {0} has no members, or one that names no object or is not finite")]
    BadGroup(usize),
    #[error("at least one object is required")]
    EmptyObjects,
    #[error("too many objects (maximum 10000)")]
    TooManyObjects,
    #[error("too many triangles (maximum 20000000)")]
    TooManyTriangles,
    #[error("object {0} has no vertices")]
    NoVertices(usize),
    #[error("object {0} has no triangles")]
    NoTriangles(usize),
    #[error("object {0} has no placements")]
    NoPlacements(usize),
    #[error("object {object}, triangle {triangle}: vertex index {index} is out of range")]
    TriangleIndexOutOfRange { object: usize, triangle: usize, index: u32 },
    #[error("object {object}, triangle {triangle} repeats a vertex index")]
    RepeatedTriangleIndex { object: usize, triangle: usize },
    #[error("object {0} has a non-finite vertex coordinate")]
    NonFiniteVertex(usize),
    #[error("object {0} has a non-finite placement")]
    NonFinitePlacement(usize),
    #[error("the 3MF package exceeds the ZIP 32-bit size limit")]
    ZipTooLarge,
    #[error("could not build the 3MF package: {0}")]
    Package(String),
}

/// The bytes of a `.3mf` package. The same input always gives the same bytes.
pub fn write(objects: &[Object]) -> Result<Vec<u8>, ThreeMfError> {
    write_grouped(objects, &[])
}

/// [`write`], with some objects assembled into groups. An object used by a group needs no
/// placement of its own.
pub fn write_grouped(objects: &[Object], groups: &[Group]) -> Result<Vec<u8>, ThreeMfError> {
    let palette = validate(objects, groups)?;
    let model = model_xml(objects, groups, &palette)?.into_bytes();
    let parts = vec![
        ("[Content_Types].xml", CONTENT_TYPES.as_bytes().to_vec()),
        ("_rels/.rels", RELATIONSHIPS.as_bytes().to_vec()),
        ("3D/3dmodel.model", model),
    ];
    zip_write(parts)
}

/// Validate all input before generating XML, and collect colors in first-use order.
fn validate(objects: &[Object], groups: &[Group]) -> Result<Vec<[u8; 3]>, ThreeMfError> {
    if groups.len() > MAX_OBJECTS {
        return Err(ThreeMfError::TooManyObjects);
    }
    let mut used = vec![false; objects.len()];
    let mut members = 0usize;
    for (index, group) in groups.iter().enumerate() {
        members = members.saturating_add(group.members.len());
        if group.members.is_empty() || members > MAX_OBJECTS {
            return Err(ThreeMfError::BadGroup(index + 1));
        }
        for member in &group.members {
            match used.get_mut(member.object) {
                Some(used) if member.at.iter().all(|c| c.is_finite()) => *used = true,
                _ => return Err(ThreeMfError::BadGroup(index + 1)),
            }
        }
    }
    if objects.is_empty() {
        return Err(ThreeMfError::EmptyObjects);
    }
    if objects.len() > MAX_OBJECTS {
        return Err(ThreeMfError::TooManyObjects);
    }

    let mut palette = Vec::new();
    let mut total_triangles = 0usize;
    for (object_index, object) in objects.iter().enumerate() {
        let object_number = object_index + 1;
        total_triangles = total_triangles.checked_add(object.triangles.len()).ok_or(ThreeMfError::TooManyTriangles)?;
        check_triangle_count(total_triangles)?;

        if object.vertices.is_empty() {
            return Err(ThreeMfError::NoVertices(object_number));
        }
        if object.triangles.is_empty() {
            return Err(ThreeMfError::NoTriangles(object_number));
        }
        if object.placements.is_empty() && !used.get(object_index).copied().unwrap_or(false) {
            return Err(ThreeMfError::NoPlacements(object_number));
        }

        if object.vertices.iter().any(|vertex| vertex.iter().any(|coordinate| !coordinate.is_finite())) {
            return Err(ThreeMfError::NonFiniteVertex(object_number));
        }
        if object.placements.iter().any(|placement| placement.iter().any(|coordinate| !coordinate.is_finite())) {
            return Err(ThreeMfError::NonFinitePlacement(object_number));
        }

        for (triangle_index, triangle) in object.triangles.iter().enumerate() {
            let [v1, v2, v3] = *triangle;
            for index in [v1, v2, v3] {
                let in_range = usize::try_from(index).ok().is_some_and(|index| index < object.vertices.len());
                if !in_range {
                    return Err(ThreeMfError::TriangleIndexOutOfRange { object: object_number, triangle: triangle_index + 1, index });
                }
            }
            if v1 == v2 || v1 == v3 || v2 == v3 {
                return Err(ThreeMfError::RepeatedTriangleIndex { object: object_number, triangle: triangle_index + 1 });
            }
        }

        if let Some(color) = object.color
            && !palette.contains(&color)
        {
            palette.try_reserve(1).map_err(|_| ThreeMfError::Package("could not allocate the color palette".into()))?;
            palette.push(color);
        }
    }
    Ok(palette)
}

/// Check the aggregate triangle budget without requiring a large test allocation.
fn check_triangle_count(total: usize) -> Result<(), ThreeMfError> {
    if total > MAX_TRIANGLES { Err(ThreeMfError::TooManyTriangles) } else { Ok(()) }
}

/// Resource IDs start at one. A palette, when present, is declared first and therefore gets ID 1.
fn resource_id(index: usize) -> Result<u32, ThreeMfError> {
    let id = index.checked_add(1).ok_or_else(|| ThreeMfError::Package("resource ID overflow".into()))?;
    u32::try_from(id).map_err(|_| ThreeMfError::Package("resource ID is out of range".into()))
}

fn object_id(index: usize, offset: usize) -> Result<u32, ThreeMfError> {
    let index = index.checked_add(offset).ok_or_else(|| ThreeMfError::Package("resource ID overflow".into()))?;
    resource_id(index)
}

/// Write the core model part. Resources are emitted before the build that references them.
fn model_xml(objects: &[Object], groups: &[Group], palette: &[[u8; 3]]) -> Result<String, ThreeMfError> {
    let palette_id = if palette.is_empty() { None } else { Some(resource_id(0)?) };
    let object_offset = if palette_id.is_some() { 1 } else { 0 };
    let mut xml = Xml::new();
    xml.push("<?xml version=\"1.0\" encoding=\"UTF-8\"?><model xmlns=\"http://schemas.microsoft.com/3dmanufacturing/core/2015/02\" unit=\"millimeter\"><resources>")?;

    if let Some(palette_id) = palette_id {
        xml.write(format_args!("<basematerials id=\"{palette_id}\">"))?;
        for (index, color) in palette.iter().enumerate() {
            let [r, g, b] = *color;
            let number = index.checked_add(1).ok_or_else(|| ThreeMfError::Package("color index overflow".into()))?;
            xml.write(format_args!("<base name=\"Color {number}\" displaycolor=\"#{r:02X}{g:02X}{b:02X}\"/>"))?;
        }
        xml.push("</basematerials>")?;
    }

    for (object_index, object) in objects.iter().enumerate() {
        let object_id = object_id(object_index, object_offset)?;
        xml.write(format_args!("<object id=\"{object_id}\" type=\"model\" name=\""))?;
        xml.push(&xml_name(&object.name)?)?;
        xml.push("\"")?;
        if let Some(color) = object.color {
            let palette_id = palette_id.ok_or_else(|| ThreeMfError::Package("color palette is missing".into()))?;
            let pindex = palette
                .iter()
                .position(|candidate| *candidate == color)
                .ok_or_else(|| ThreeMfError::Package("object color is missing from the palette".into()))?;
            let pindex = u32::try_from(pindex).map_err(|_| ThreeMfError::Package("color index is out of range".into()))?;
            xml.write(format_args!(" pid=\"{palette_id}\" pindex=\"{pindex}\""))?;
        }
        xml.push("><mesh><vertices>")?;
        for vertex in &object.vertices {
            xml.push("<vertex")?;
            for (axis, value) in vertex.iter().enumerate() {
                let attribute = match axis {
                    0 => "x",
                    1 => "y",
                    2 => "z",
                    _ => return Err(ThreeMfError::Package("vertex has an invalid axis".into())),
                };
                xml.write(format_args!(" {attribute}=\"{value}\""))?;
            }
            xml.push("/>")?;
        }
        xml.push("</vertices><triangles>")?;
        for triangle in &object.triangles {
            let [v1, v2, v3] = *triangle;
            xml.write(format_args!("<triangle v1=\"{v1}\" v2=\"{v2}\" v3=\"{v3}\"/>"))?;
        }
        xml.push("</triangles></mesh></object>")?;
    }

    // Groups come after the objects they are made of, with the ids that follow theirs.
    for (index, group) in groups.iter().enumerate() {
        let id = object_id(objects.len().saturating_add(index), object_offset)?;
        xml.write(format_args!("<object id=\"{id}\" type=\"model\" name=\""))?;
        xml.push(&xml_name(&group.name)?)?;
        xml.push("\"><components>")?;
        for member in &group.members {
            let part = object_id(member.object, object_offset)?;
            let [x, y, z] = member.at;
            xml.write(format_args!("<component objectid=\"{part}\" transform=\"1 0 0 0 1 0 0 0 1 {x} {y} {z}\"/>"))?;
        }
        xml.push("</components></object>")?;
    }

    xml.push("</resources><build>")?;
    for (object_index, object) in objects.iter().enumerate() {
        let object_id = object_id(object_index, object_offset)?;
        for placement in &object.placements {
            xml.write(format_args!("<item objectid=\"{object_id}\" transform=\"1 0 0 0 1 0 0 0 1"))?;
            for value in placement.iter() {
                xml.write(format_args!(" {value}"))?;
            }
            xml.push("\"/>")?;
        }
    }
    for index in 0..groups.len() {
        let id = object_id(objects.len().saturating_add(index), object_offset)?;
        xml.write(format_args!("<item objectid=\"{id}\" transform=\"1 0 0 0 1 0 0 0 1 0 0 0\"/>"))?;
    }
    xml.push("</build></model>")?;
    Ok(xml.text)
}

/// A string builder which checks input-derived sizes before reserving or appending.
struct Xml {
    text: String,
    error: Option<ThreeMfError>,
}

impl fmt::Write for Xml {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        match push_string(&mut self.text, text) {
            Ok(()) => Ok(()),
            Err(error) => {
                self.error = Some(error);
                Err(fmt::Error)
            }
        }
    }
}

impl Xml {
    fn new() -> Self {
        Self { text: String::new(), error: None }
    }

    fn push(&mut self, text: &str) -> Result<(), ThreeMfError> {
        push_string(&mut self.text, text)
    }

    fn write(&mut self, args: fmt::Arguments<'_>) -> Result<(), ThreeMfError> {
        let result = fmt::write(&mut *self, args);
        if let Some(error) = self.error.take() { Err(error) } else { result.map_err(|_| ThreeMfError::Package("could not format XML".into())) }
    }
}

fn push_string(out: &mut String, text: &str) -> Result<(), ThreeMfError> {
    let end = out.len().checked_add(text.len()).ok_or(ThreeMfError::ZipTooLarge)?;
    if end > MAX_PART_SIZE {
        return Err(ThreeMfError::ZipTooLarge);
    }
    out.try_reserve(text.len()).map_err(|_| ThreeMfError::Package("could not allocate XML output".into()))?;
    out.push_str(text);
    Ok(())
}

/// XML 1.0 characters, excluding surrogates (which Rust `char` cannot contain).
fn is_xml_char(character: char) -> bool {
    let value = character as u32;
    matches!(value, 0x9 | 0xA | 0xD | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF)
}

/// Remove characters XML 1.0 cannot represent and escape all five predefined entities.
fn xml_name(name: &str) -> Result<String, ThreeMfError> {
    let mut out = String::new();
    for character in name.chars() {
        if !is_xml_char(character) {
            continue;
        }
        let mut buffer = [0u8; 4];
        let escaped: &str = match character {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' => "&gt;",
            '"' => "&quot;",
            '\'' => "&apos;",
            _ => character.encode_utf8(&mut buffer),
        };
        push_string(&mut out, escaped)?;
    }
    Ok(out)
}

const CONTENT_TYPES: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>",
    "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">",
    "<Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>",
    "<Default Extension=\"model\" ContentType=\"application/vnd.ms-package.3dmanufacturing-3dmodel+xml\"/>",
    "</Types>"
);

const RELATIONSHIPS: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>",
    "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
    "<Relationship Id=\"rel0\" Type=\"http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel\" Target=\"/3D/3dmodel.model\"/>",
    "</Relationships>"
);

/// Write a non-ZIP64 archive. All names are ASCII, so no UTF-8 flag or extra field is needed.
fn zip_write(parts: Vec<(&'static str, Vec<u8>)>) -> Result<Vec<u8>, ThreeMfError> {
    let entry_count = zip_u16(parts.len())?;
    let mut out = Vec::new();
    let mut central = Vec::new();

    for (name, data) in parts {
        let name_len = zip_u16(name.len())?;
        let uncompressed_size = zip_u32(data.len() as u128)?;
        let compressed = miniz_oxide::deflate::compress_to_vec(&data, 6);
        let compressed_size = zip_u32(compressed.len() as u128)?;
        let offset = zip_u32(out.len() as u128)?;
        let crc = crc32(&data)?;

        let mut local = Vec::new();
        local.try_reserve(30).map_err(|_| ThreeMfError::Package("could not allocate a ZIP local header".into()))?;
        push_u32(&mut local, 0x0403_4b50);
        push_u16(&mut local, 20); // version needed: DEFLATE
        push_u16(&mut local, 0); // flags
        push_u16(&mut local, 8); // method: DEFLATE
        push_u16(&mut local, 0); // 00:00:00
        push_u16(&mut local, 0x0021); // 1980-01-01
        push_u32(&mut local, crc);
        push_u32(&mut local, compressed_size);
        push_u32(&mut local, uncompressed_size);
        push_u16(&mut local, name_len);
        push_u16(&mut local, 0); // extra length
        append_zip(&mut out, &local)?;
        append_zip(&mut out, name.as_bytes())?;
        append_zip(&mut out, &compressed)?;

        let mut central_header = Vec::new();
        central_header.try_reserve(46).map_err(|_| ThreeMfError::Package("could not allocate a ZIP central header".into()))?;
        push_u32(&mut central_header, 0x0201_4b50);
        push_u16(&mut central_header, 20); // version made by
        push_u16(&mut central_header, 20); // version needed
        push_u16(&mut central_header, 0); // flags
        push_u16(&mut central_header, 8); // method
        push_u16(&mut central_header, 0); // time
        push_u16(&mut central_header, 0x0021); // date
        push_u32(&mut central_header, crc);
        push_u32(&mut central_header, compressed_size);
        push_u32(&mut central_header, uncompressed_size);
        push_u16(&mut central_header, name_len);
        push_u16(&mut central_header, 0); // extra length
        push_u16(&mut central_header, 0); // comment length
        push_u16(&mut central_header, 0); // disk number
        push_u16(&mut central_header, 0); // internal attributes
        push_u32(&mut central_header, 0); // external attributes
        push_u32(&mut central_header, offset);
        append_zip(&mut central, &central_header)?;
        append_zip(&mut central, name.as_bytes())?;
    }

    let central_offset = zip_u32(out.len() as u128)?;
    let central_size = zip_u32(central.len() as u128)?;
    append_zip(&mut out, &central)?;

    let mut end = Vec::new();
    end.try_reserve(22).map_err(|_| ThreeMfError::Package("could not allocate a ZIP end record".into()))?;
    push_u32(&mut end, 0x0605_4b50);
    push_u16(&mut end, 0); // this disk
    push_u16(&mut end, 0); // central directory disk
    push_u16(&mut end, entry_count);
    push_u16(&mut end, entry_count);
    push_u32(&mut end, central_size);
    push_u32(&mut end, central_offset);
    push_u16(&mut end, 0); // comment length
    append_zip(&mut out, &end)?;
    Ok(out)
}

fn append_zip(out: &mut Vec<u8>, bytes: &[u8]) -> Result<(), ThreeMfError> {
    let end = out.len().checked_add(bytes.len()).ok_or(ThreeMfError::ZipTooLarge)?;
    if end > MAX_PART_SIZE {
        return Err(ThreeMfError::ZipTooLarge);
    }
    out.try_reserve(bytes.len()).map_err(|_| ThreeMfError::Package("could not allocate ZIP output".into()))?;
    out.extend_from_slice(bytes);
    Ok(())
}

fn zip_u16(value: usize) -> Result<u16, ThreeMfError> {
    u16::try_from(value).map_err(|_| ThreeMfError::ZipTooLarge)
}

fn zip_u32(value: u128) -> Result<u32, ThreeMfError> {
    u32::try_from(value).map_err(|_| ThreeMfError::ZipTooLarge)
}

fn push_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

/// CRC-32 (IEEE), with the table generated once rather than a dependency or a lookup-less loop.
fn crc32(data: &[u8]) -> Result<u32, ThreeMfError> {
    let table = crc32_table();
    let mut crc = 0xffff_ffffu32;
    for &byte in data {
        let index = ((crc ^ u32::from(byte)) & 0xff) as usize;
        let Some(&entry) = table.get(index) else {
            return Err(ThreeMfError::Package("CRC-32 table lookup failed".into()));
        };
        crc = (crc >> 8) ^ entry;
    }
    Ok(!crc)
}

fn crc32_table() -> &'static [u32; 256] {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        std::array::from_fn(|index| {
            let mut value = index as u32;
            for _ in 0..8 {
                value = if value & 1 == 1 { 0xedb8_8320 ^ (value >> 1) } else { value >> 1 };
            }
            value
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use quick_xml::events::{BytesStart, Event};
    use quick_xml::{Reader, XmlVersion};
    use std::io::{Cursor, Read};

    #[derive(Debug, Default)]
    struct ParsedObject {
        id: u32,
        name: String,
        kind: String,
        pid: Option<u32>,
        pindex: Option<u32>,
        vertices: Vec<[f64; 3]>,
        triangles: Vec<[u32; 3]>,
    }

    #[derive(Debug, Default)]
    struct ParsedModel {
        unit: String,
        objects: Vec<ParsedObject>,
        palettes: Vec<(u32, Vec<String>)>,
        items: Vec<(u32, String)>,
    }

    /// Read a part through the independent `zip` crate, never through the writer's ZIP code.
    fn part(bytes: &[u8], name: &str) -> String {
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut file = archive.by_name(name).unwrap();
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        text
    }

    fn attr(element: &BytesStart, name: &str) -> Option<String> {
        for attribute in element.attributes().flatten() {
            if attribute.key.into_inner().as_bytes() == name.as_bytes() {
                return attribute.normalized_value(XmlVersion::Explicit1_0).ok().map(|value| value.into_owned());
            }
        }
        None
    }

    fn required(element: &BytesStart, name: &str) -> String {
        attr(element, name).unwrap_or_else(|| panic!("missing XML attribute {name}"))
    }

    fn required_u32(element: &BytesStart, name: &str) -> u32 {
        required(element, name).parse().unwrap()
    }

    fn required_f64(element: &BytesStart, name: &str) -> f64 {
        required(element, name).parse().unwrap()
    }

    fn optional_u32(element: &BytesStart, name: &str) -> Option<u32> {
        attr(element, name).map(|value| value.parse().unwrap())
    }

    /// A small event-driven reader for the elements emitted by the core writer.
    fn handle_element(
        element: &BytesStart,
        parsed: &mut ParsedModel,
        current_object: &mut Option<usize>,
        current_palette: &mut Option<usize>,
        in_build: &mut bool,
    ) {
        let name = element.name();
        match name.into_inner().as_bytes() {
            b"model" => parsed.unit = required(element, "unit"),
            b"basematerials" => {
                let id = required_u32(element, "id");
                parsed.palettes.push((id, Vec::new()));
                *current_palette = Some(parsed.palettes.len() - 1);
            }
            b"object" => {
                parsed.objects.push(ParsedObject {
                    id: required_u32(element, "id"),
                    name: required(element, "name"),
                    kind: required(element, "type"),
                    pid: optional_u32(element, "pid"),
                    pindex: optional_u32(element, "pindex"),
                    ..ParsedObject::default()
                });
                *current_object = Some(parsed.objects.len() - 1);
            }
            b"build" => *in_build = true,
            b"base" => {
                if let Some(palette) = *current_palette {
                    let (_, bases) = parsed.palettes.get_mut(palette).unwrap();
                    bases.push(required(element, "displaycolor"));
                }
            }
            b"vertex" => {
                if let Some(object) = *current_object {
                    let object = parsed.objects.get_mut(object).unwrap();
                    object.vertices.push([required_f64(element, "x"), required_f64(element, "y"), required_f64(element, "z")]);
                }
            }
            b"triangle" => {
                if let Some(object) = *current_object {
                    let object = parsed.objects.get_mut(object).unwrap();
                    object.triangles.push([required_u32(element, "v1"), required_u32(element, "v2"), required_u32(element, "v3")]);
                }
            }
            b"item" if *in_build => parsed.items.push((required_u32(element, "objectid"), required(element, "transform"))),
            _ => {}
        }
    }

    fn parse_model(xml: &str) -> ParsedModel {
        let mut reader = Reader::from_str(xml);
        reader.config_mut().trim_text(true);
        let mut parsed = ParsedModel::default();
        let mut current_object = None;
        let mut current_palette = None;
        let mut in_build = false;
        loop {
            match reader.read_event().unwrap() {
                Event::Start(element) | Event::Empty(element) => {
                    handle_element(&element, &mut parsed, &mut current_object, &mut current_palette, &mut in_build);
                }
                Event::End(element) => {
                    let name = element.name();
                    match name.into_inner().as_bytes() {
                        b"object" => current_object = None,
                        b"basematerials" => current_palette = None,
                        b"build" => in_build = false,
                        _ => {}
                    }
                }
                Event::Eof => break,
                _ => {}
            }
        }
        parsed
    }

    fn color_of<'a>(model: &'a ParsedModel, object: &ParsedObject) -> Option<&'a str> {
        let pid = object.pid?;
        let pindex = usize::try_from(object.pindex?).ok()?;
        let (_, bases) = model.palettes.iter().find(|(id, _)| *id == pid)?;
        bases.get(pindex).map(String::as_str)
    }

    fn assert_transform(actual: &str, expected: [f64; 3]) {
        let values: Vec<f64> = actual.split_whitespace().map(|value| value.parse().unwrap()).collect();
        assert_eq!(values.len(), 12);
        assert_eq!(&values[..9], &[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);
        assert_eq!(&values[9..], expected.as_slice());
    }

    fn valid_object() -> Object {
        Object {
            name: "Triangle".into(),
            color: Some([10, 20, 30]),
            vertices: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            triangles: vec![[0, 1, 2]],
            placements: vec![[0.0, 0.0, 0.0]],
        }
    }

    #[test]
    fn round_trip_two_objects_through_zip_and_xml() {
        let objects = vec![
            Object {
                name: "First".into(),
                color: Some([255, 0, 0]),
                vertices: vec![[0.0, 0.0, 0.0], [1.5, 0.0, 0.0], [0.0, 2.5, 0.0], [0.0, 0.0, 3.5]],
                triangles: vec![[0, 1, 2], [0, 1, 3]],
                placements: vec![[1.0, 2.0, 3.0]],
            },
            Object {
                name: "Second".into(),
                color: Some([0, 128, 255]),
                vertices: vec![[-1.0, 0.0, 0.0], [0.0, 4.0, 0.0], [2.0, 0.0, 0.0]],
                triangles: vec![[0, 1, 2]],
                placements: vec![[-4.0, 5.0, 6.0]],
            },
        ];
        let bytes = write(&objects).unwrap();
        assert_eq!(&bytes[10..14], &[0, 0, 0x21, 0]); // fixed time and 1980-01-01 date
        let xml = part(&bytes, "3D/3dmodel.model");
        let parsed = parse_model(&xml);

        assert_eq!(parsed.unit, "millimeter");
        assert!(xml.contains("xmlns=\"http://schemas.microsoft.com/3dmanufacturing/core/2015/02\""));
        assert_eq!(parsed.objects.len(), 2);
        assert_eq!(parsed.palettes.len(), 1);
        assert_eq!(parsed.palettes[0].1.len(), 2);
        assert!(xml.find("<basematerials").unwrap() < xml.find("<object ").unwrap());

        for (index, expected) in objects.iter().enumerate() {
            let actual = parsed.objects.get(index).unwrap();
            assert_eq!(actual.name, expected.name);
            assert_eq!(actual.kind, "model");
            assert_eq!(&actual.vertices, &expected.vertices);
            assert_eq!(&actual.triangles, &expected.triangles);
            let expected_color = expected.color.map(|[r, g, b]| format!("#{r:02X}{g:02X}{b:02X}"));
            assert_eq!(color_of(&parsed, actual), expected_color.as_deref());

            let items: Vec<&str> = parsed.items.iter().filter(|(id, _)| *id == actual.id).map(|(_, transform)| transform.as_str()).collect();
            assert_eq!(items.len(), expected.placements.len());
            for (transform, placement) in items.iter().zip(expected.placements.iter()) {
                assert_transform(transform, *placement);
            }
        }

        let mut ids: Vec<u32> = parsed.objects.iter().map(|object| object.id).collect();
        if let Some((id, _)) = parsed.palettes.first() {
            ids.push(*id);
        }
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 3);
        assert!(ids.iter().all(|id| *id >= 1));

        let content_types = part(&bytes, "[Content_Types].xml");
        assert!(content_types.contains("application/vnd.ms-package.3dmanufacturing-3dmodel+xml"));
        let relationships = part(&bytes, "_rels/.rels");
        assert!(relationships.contains("http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"));
        assert!(relationships.contains("Target=\"/3D/3dmodel.model\""));
    }

    #[test]
    fn one_object_with_several_placements_writes_several_items() {
        let mut object = valid_object();
        object.placements = vec![[1.0, 2.0, 3.0], [-4.0, 5.5, 6.0], [0.0, 0.0, 0.0]];
        let bytes = write(&[object]).unwrap();
        let parsed = parse_model(&part(&bytes, "3D/3dmodel.model"));
        assert_eq!(parsed.objects.len(), 1);
        assert_eq!(parsed.items.len(), 3);
        for (item, expected) in parsed.items.iter().zip([[1.0, 2.0, 3.0], [-4.0, 5.5, 6.0], [0.0, 0.0, 0.0]]) {
            assert_eq!(item.0, parsed.objects[0].id);
            assert_transform(&item.1, expected);
        }
    }

    #[test]
    fn names_are_escaped_and_xml_controls_are_removed() {
        let mut object = valid_object();
        object.name = "A <&\"> ' \u{1}B".into();
        let bytes = write(&[object]).unwrap();
        let xml = part(&bytes, "3D/3dmodel.model");
        assert!(!xml.contains('\u{1}'));
        assert!(xml.contains("A &lt;&amp;&quot;&gt; &apos; B"));
        let parsed = parse_model(&xml);
        assert_eq!(parsed.objects[0].name, "A <&\"> ' B");
    }

    #[test]
    fn repeated_colors_share_one_base_material_entry() {
        let mut first = valid_object();
        first.color = Some([1, 2, 3]);
        let mut second = valid_object();
        second.color = Some([1, 2, 3]);
        let bytes = write(&[first, second]).unwrap();
        let parsed = parse_model(&part(&bytes, "3D/3dmodel.model"));
        assert_eq!(parsed.palettes.len(), 1);
        assert_eq!(parsed.palettes[0].1.len(), 1);
        assert_eq!(parsed.objects[0].pindex, parsed.objects[1].pindex);
    }

    #[test]
    fn no_color_writes_no_material_reference() {
        let mut object = valid_object();
        object.color = None;
        let bytes = write(&[object]).unwrap();
        let parsed = parse_model(&part(&bytes, "3D/3dmodel.model"));
        assert!(parsed.palettes.is_empty());
        assert_eq!(parsed.objects[0].pid, None);
        assert_eq!(parsed.objects[0].pindex, None);
    }

    #[test]
    fn a_group_is_one_item_made_of_components() {
        let mut piece = valid_object();
        piece.placements.clear();
        let group =
            Group { name: "Pair".into(), members: vec![Member { object: 0, at: [0.0, 0.0, 0.0] }, Member { object: 0, at: [5.0, 0.0, 1.0] }] };
        let bytes = write_grouped(std::slice::from_ref(&piece), std::slice::from_ref(&group)).unwrap();
        let xml = self::part(&bytes, "3D/3dmodel.model");
        assert!(xml.contains("<object id=\"3\" type=\"model\" name=\"Pair\"><components><component objectid=\"2\""), "{xml}");
        assert!(xml.contains("transform=\"1 0 0 0 1 0 0 0 1 5 0 1\"/></components>"), "{xml}");
        assert_eq!(xml.matches("<item ").count(), 1);
        assert!(xml.contains("<item objectid=\"3\""), "{xml}");

        let lost = Group { name: "x".into(), members: vec![Member { object: 7, at: [0.0; 3] }] };
        assert!(matches!(write_grouped(&[valid_object()], &[lost]), Err(ThreeMfError::BadGroup(1))));
        assert!(matches!(write(&[piece]), Err(ThreeMfError::NoPlacements(1))));
    }

    #[test]
    fn repeated_calls_are_byte_for_byte_deterministic() {
        let objects = vec![valid_object(), valid_object()];
        assert_eq!(write(&objects).unwrap(), write(&objects).unwrap());
    }

    #[test]
    fn rejects_empty_and_incomplete_objects() {
        assert!(matches!(write(&[]), Err(ThreeMfError::EmptyObjects)));

        let mut object = valid_object();
        object.vertices.clear();
        assert!(matches!(write(&[object]), Err(ThreeMfError::NoVertices(_))));

        let mut object = valid_object();
        object.triangles.clear();
        assert!(matches!(write(&[object]), Err(ThreeMfError::NoTriangles(_))));

        let mut object = valid_object();
        object.placements.clear();
        assert!(matches!(write(&[object]), Err(ThreeMfError::NoPlacements(_))));
    }

    #[test]
    fn rejects_invalid_triangle_indices() {
        let mut object = valid_object();
        object.triangles = vec![[0, 1, 3]];
        assert!(matches!(write(&[object]), Err(ThreeMfError::TriangleIndexOutOfRange { .. })));

        let mut object = valid_object();
        object.triangles = vec![[0, 1, 1]];
        assert!(matches!(write(&[object]), Err(ThreeMfError::RepeatedTriangleIndex { .. })));
    }

    #[test]
    fn rejects_non_finite_coordinates_and_placements() {
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut object = valid_object();
            object.vertices[0][1] = value;
            assert!(matches!(write(&[object]), Err(ThreeMfError::NonFiniteVertex(_))));

            let mut object = valid_object();
            object.placements[0][2] = value;
            assert!(matches!(write(&[object]), Err(ThreeMfError::NonFinitePlacement(_))));
        }
    }

    #[test]
    fn rejects_excessive_quantities_without_large_allocations() {
        let objects = vec![Object::default(); MAX_OBJECTS + 1];
        assert!(matches!(write(&objects), Err(ThreeMfError::TooManyObjects)));
        // Exercise the aggregate limit itself without allocating more than 20 million triangles.
        assert!(matches!(check_triangle_count(MAX_TRIANGLES + 1), Err(ThreeMfError::TooManyTriangles)));
    }

    #[test]
    fn rejects_zip_32_bit_size_overflow() {
        assert!(matches!(zip_u32(u128::from(u32::MAX) + 1), Err(ThreeMfError::ZipTooLarge)));
        assert!(zip_u32(u128::from(u32::MAX)).is_ok());
    }
}
