//! Bounded, dependency-free CMSIS-SVD XML parser for peripheral & register inspection.

use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::Path};

const MAX_SVD_BYTES: usize = 16 * 1024 * 1024;
const MAX_XML_DEPTH: usize = 64;

/// Parsed CMSIS-SVD device description.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SvdDevice {
    /// Device name from `<device><name>`.
    pub name: String,
    /// SVD schema/device version if declared.
    pub version: Option<String>,
    /// Device description text.
    pub description: Option<String>,
    /// Addressable unit size in bits (normally 8).
    pub address_unit_bits: u32,
    /// Default register width in bits (normally 32).
    pub width: u32,
    /// Declared peripherals with `derivedFrom` inheritance resolved.
    pub peripherals: Vec<Peripheral>,
}

/// Peripheral block inside an SVD device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Peripheral {
    /// Peripheral identifier (e.g. `GPIOA`, `RCC`, `USART2`).
    pub name: String,
    /// Optional peripheral description.
    pub description: Option<String>,
    /// Base memory-mapped address.
    pub base_address: u64,
    /// Optional address block size in bytes.
    pub size: Option<u64>,
    /// Parent peripheral name when `<peripheral derivedFrom="...">` is used.
    pub derived_from: Option<String>,
    /// Registers belonging to this peripheral.
    pub registers: Vec<Register>,
}

/// Memory-mapped register definition inside a peripheral.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Register {
    /// Register identifier (e.g. `MODER`, `CR`, `SR`).
    pub name: String,
    /// Optional register description.
    pub description: Option<String>,
    /// Byte offset relative to the peripheral base address.
    pub address_offset: u64,
    /// Register bit width (e.g. 32, 16, 8).
    pub size: u32,
    /// Access policy (`read-only`, `write-only`, `read-write`, etc.).
    pub access: Option<String>,
    /// Hardware reset value if declared.
    pub reset_value: Option<u64>,
    /// Bit fields defined within the register.
    pub fields: Vec<BitField>,
}

/// Named bit field inside a register.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BitField {
    /// Field identifier.
    pub name: String,
    /// Optional field description.
    pub description: Option<String>,
    /// Least-significant bit position (0-based).
    pub bit_offset: u8,
    /// Number of bits spanned by the field.
    pub bit_width: u8,
    /// Optional field-level access override.
    pub access: Option<String>,
}

/// One decoded bit field extracted from a live register value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecodedField {
    /// Field name.
    pub name: String,
    /// Least-significant bit position.
    pub bit_offset: u8,
    /// Width in bits.
    pub bit_width: u8,
    /// Extracted unsigned integer value for this field.
    pub value: u64,
    /// Field description if present in the SVD.
    pub description: Option<String>,
}

/// Resolved peripheral + register match (including absolute memory address).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegisterMatch {
    /// Peripheral name.
    pub peripheral: String,
    /// Register name.
    pub register: String,
    /// Absolute target address (`peripheral.base_address + register.address_offset`).
    pub absolute_address: u64,
    /// Register offset within the peripheral.
    pub offset: u64,
    /// Width in bits.
    pub size: u32,
    /// Access policy.
    pub access: Option<String>,
    /// Reset value.
    pub reset_value: Option<u64>,
    /// Defined bit fields.
    pub fields: Vec<BitField>,
}

impl Register {
    /// Decode a raw register value into each defined bit field (sorted LSB first).
    pub fn decode(&self, raw_value: u64) -> Vec<DecodedField> {
        let mut fields = self.fields.clone();
        fields.sort_by_key(|f| f.bit_offset);
        fields
            .into_iter()
            .map(|f| {
                let shifted = if f.bit_offset >= 64 {
                    0
                } else {
                    raw_value >> f.bit_offset
                };
                let value = match f.bit_width {
                    0 => 0,
                    w if w >= 64 => shifted,
                    w => shifted & ((1u64 << w) - 1),
                };
                DecodedField {
                    name: f.name,
                    bit_offset: f.bit_offset,
                    bit_width: f.bit_width,
                    value,
                    description: f.description,
                }
            })
            .collect()
    }
}

impl SvdDevice {
    /// Load and parse an SVD file from disk with a 16 MiB size cap.
    pub fn from_file(path: &Path) -> Result<Self> {
        let meta = fs::metadata(path)?;
        if meta.len() > MAX_SVD_BYTES as u64 {
            return Err(Error(format!(
                "SVD file {} exceeds {} MiB limit",
                path.display(),
                MAX_SVD_BYTES / (1024 * 1024)
            )));
        }
        let xml = fs::read_to_string(path)?;
        Self::parse(&xml)
    }

    /// Parse a CMSIS-SVD XML document in memory.
    pub fn parse(xml: &str) -> Result<Self> {
        if xml.len() > MAX_SVD_BYTES {
            return Err(Error("SVD document exceeds maximum size limit".into()));
        }
        let root = parse_xml_document(xml)?;
        if local_name(&root.tag) != "device" {
            return Err(Error(format!(
                "Expected <device> root element in SVD, found <{}>",
                root.tag
            )));
        }

        let name = root.child_text("name").unwrap_or_else(|| "unknown".into());
        let version = root.child_text("version");
        let description = root.child_text("description");
        let address_unit_bits = root
            .child_text("addressUnitBits")
            .and_then(|s| parse_svd_int(&s))
            .map(|v| v as u32)
            .filter(|&v| v > 0)
            .unwrap_or(8);
        let default_width = root
            .child_text("width")
            .and_then(|s| parse_svd_int(&s))
            .map(|v| v as u32)
            .filter(|&v| v > 0)
            .unwrap_or(32);

        let mut peripherals = Vec::new();
        if let Some(periphs_node) = root.child("peripherals") {
            for p_node in periphs_node.children_named("peripheral") {
                let p_name = match p_node.child_text("name") {
                    Some(n) if !n.is_empty() => n,
                    _ => continue,
                };
                let p_desc = p_node.child_text("description");
                let base_address = p_node
                    .child_text("baseAddress")
                    .and_then(|s| parse_svd_int(&s))
                    .unwrap_or(0);
                let size = p_node
                    .child("addressBlock")
                    .and_then(|ab| ab.child_text("size"))
                    .and_then(|s| parse_svd_int(&s));
                let derived_from = p_node.attr("derivedFrom").map(str::to_string);
                let reg_width = p_node
                    .child_text("width")
                    .and_then(|s| parse_svd_int(&s))
                    .map(|v| v as u32)
                    .filter(|&v| v > 0)
                    .unwrap_or(default_width);

                let mut registers = Vec::new();
                if let Some(regs_node) = p_node.child("registers") {
                    collect_registers(regs_node, &p_name, reg_width, &mut registers);
                }
                peripherals.push(Peripheral {
                    name: p_name,
                    description: p_desc,
                    base_address,
                    size,
                    derived_from,
                    registers,
                });
            }
        }

        resolve_derived_peripherals(&mut peripherals);

        Ok(Self {
            name,
            version,
            description,
            address_unit_bits,
            width: default_width,
            peripherals,
        })
    }

    /// Look up a peripheral by name (case-insensitive).
    pub fn find_peripheral(&self, name: &str) -> Option<&Peripheral> {
        let needle = name.trim();
        self.peripherals
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(needle))
    }

    /// Find registers matching `PERIPH.REG` or a register/peripheral query (case-insensitive).
    pub fn find_register(&self, query: &str) -> Vec<RegisterMatch> {
        let q = query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for p in &self.peripherals {
            for r in &p.registers {
                let full = format!("{}.{}", p.name, r.name).to_ascii_lowercase();
                let reg_l = r.name.to_ascii_lowercase();
                if full == q || reg_l == q || full.contains(&q) {
                    out.push(make_match(p, r));
                }
            }
        }
        out
    }

    /// Resolve a physical address and decode its raw value into named bit fields in one read-only call.
    pub fn decode_address(
        &self,
        addr: u64,
        raw_value: u64,
    ) -> Option<(RegisterMatch, Vec<DecodedField>)> {
        let m = self.lookup_address(addr)?;
        let reg = self
            .find_peripheral(&m.peripheral)?
            .registers
            .iter()
            .find(|r| r.name == m.register)?;
        let decoded = reg.decode(raw_value);
        Some((m, decoded))
    }

    /// Resolve a physical memory-mapped address to its SVD peripheral and register.
    pub fn lookup_address(&self, addr: u64) -> Option<RegisterMatch> {
        for p in &self.peripherals {
            let block_end = p
                .size
                .map(|sz| p.base_address.saturating_add(sz))
                .unwrap_or(u64::MAX);
            if addr < p.base_address || addr >= block_end {
                continue;
            }
            for r in &p.registers {
                let r_start = p.base_address.saturating_add(r.address_offset);
                let byte_len = u64::from(r.size.max(8).div_ceil(8));
                let r_end = r_start.saturating_add(byte_len);
                if addr >= r_start && addr < r_end {
                    return Some(make_match(p, r));
                }
            }
        }
        None
    }
}

fn make_match(p: &Peripheral, r: &Register) -> RegisterMatch {
    RegisterMatch {
        peripheral: p.name.clone(),
        register: r.name.clone(),
        absolute_address: p.base_address.saturating_add(r.address_offset),
        offset: r.address_offset,
        size: r.size,
        access: r.access.clone(),
        reset_value: r.reset_value,
        fields: r.fields.clone(),
    }
}

fn collect_registers(node: &XmlNode, prefix: &str, default_width: u32, out: &mut Vec<Register>) {
    for r_node in node.children_named("register") {
        let Some(name) = r_node.child_text("name").filter(|n| !n.is_empty()) else {
            continue;
        };
        let description = r_node.child_text("description");
        let address_offset = r_node
            .child_text("addressOffset")
            .and_then(|s| parse_svd_int(&s))
            .unwrap_or(0);
        let size = r_node
            .child_text("size")
            .and_then(|s| parse_svd_int(&s))
            .map(|v| v as u32)
            .filter(|&v| v > 0)
            .unwrap_or(default_width);
        let access = r_node.child_text("access");
        let reset_value = r_node
            .child_text("resetValue")
            .and_then(|s| parse_svd_int(&s));

        let mut fields = Vec::new();
        if let Some(fields_node) = r_node.child("fields") {
            for f_node in fields_node.children_named("field") {
                let Some(f_name) = f_node.child_text("name").filter(|n| !n.is_empty()) else {
                    continue;
                };
                let Some((bit_offset, bit_width)) = parse_bit_span(f_node) else {
                    continue;
                };
                fields.push(BitField {
                    name: f_name,
                    description: f_node.child_text("description"),
                    bit_offset,
                    bit_width,
                    access: f_node.child_text("access"),
                });
            }
        }
        fields.sort_by_key(|f| f.bit_offset);
        out.push(Register {
            name,
            description,
            address_offset,
            size,
            access,
            reset_value,
            fields,
        });
    }
    // Support basic nested <cluster> blocks by folding cluster offset into child registers.
    for cluster in node.children_named("cluster") {
        let cluster_name = cluster
            .child_text("name")
            .unwrap_or_else(|| format!("{prefix}_cluster"));
        let cluster_off = cluster
            .child_text("addressOffset")
            .and_then(|s| parse_svd_int(&s))
            .unwrap_or(0);
        let mut inner = Vec::new();
        collect_registers(cluster, &cluster_name, default_width, &mut inner);
        for mut reg in inner {
            reg.name = format!("{cluster_name}.{}", reg.name);
            reg.address_offset = reg.address_offset.saturating_add(cluster_off);
            out.push(reg);
        }
    }
}

type DerivedSnapshot = (Option<u64>, Vec<Register>, Option<String>);

fn resolve_derived_peripherals(peripherals: &mut [Peripheral]) {
    let mut by_name: BTreeMap<String, DerivedSnapshot> = BTreeMap::new();
    for p in peripherals.iter() {
        by_name.insert(
            p.name.clone(),
            (p.size, p.registers.clone(), p.derived_from.clone()),
        );
    }
    for p in peripherals.iter_mut() {
        let Some(mut parent_name) = p.derived_from.clone() else {
            continue;
        };
        let mut hops = 0usize;
        while hops < 16 {
            hops += 1;
            let Some((p_size, p_regs, next_parent)) = by_name.get(&parent_name) else {
                break;
            };
            if p.size.is_none() {
                p.size = *p_size;
            }
            if p.registers.is_empty() && !p_regs.is_empty() {
                p.registers = p_regs.clone();
                break;
            }
            match next_parent {
                Some(n) if n != &p.name => parent_name = n.clone(),
                _ => break,
            }
        }
    }
}

fn parse_bit_span(field: &XmlNode) -> Option<(u8, u8)> {
    if let Some(range) = field.child_text("bitRange") {
        let inner = range.trim().trim_start_matches('[').trim_end_matches(']');
        if let Some((a, b)) = inner.split_once(':') {
            let msb = a.trim().parse::<u8>().ok()?;
            let lsb = b.trim().parse::<u8>().ok()?;
            let (lo, hi) = if lsb <= msb { (lsb, msb) } else { (msb, lsb) };
            return Some((lo, hi - lo + 1));
        }
    }
    if let Some(offset) = field
        .child_text("bitOffset")
        .and_then(|s| parse_svd_int(&s))
    {
        let width = field
            .child_text("bitWidth")
            .and_then(|s| parse_svd_int(&s))
            .unwrap_or(1);
        return Some((offset as u8, (width as u8).max(1)));
    }
    if let (Some(lsb), Some(msb)) = (
        field.child_text("lsb").and_then(|s| parse_svd_int(&s)),
        field.child_text("msb").and_then(|s| parse_svd_int(&s)),
    ) {
        let (lo, hi) = if lsb <= msb { (lsb, msb) } else { (msb, lsb) };
        return Some((lo as u8, (hi - lo + 1) as u8));
    }
    None
}

fn parse_svd_int(raw: &str) -> Option<u64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        return u64::from_str_radix(&hex.replace('_', ""), 16).ok();
    }
    if let Some(bin) = s
        .strip_prefix('#')
        .or_else(|| s.strip_prefix("0b"))
        .or_else(|| s.strip_prefix("0B"))
    {
        return u64::from_str_radix(&bin.replace(['_', 'x', 'X'], ""), 2).ok();
    }
    s.replace('_', "").parse::<u64>().ok()
}

fn local_name(tag: &str) -> &str {
    tag.rsplit_once(':').map(|(_, r)| r).unwrap_or(tag)
}

#[derive(Debug)]
struct XmlNode {
    tag: String,
    attrs: Vec<(String, String)>,
    text: String,
    children: Vec<XmlNode>,
}

impl XmlNode {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    fn child(&self, name: &str) -> Option<&XmlNode> {
        self.children.iter().find(|c| local_name(&c.tag) == name)
    }

    fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a XmlNode> {
        self.children
            .iter()
            .filter(move |c| local_name(&c.tag) == name)
    }

    fn child_text(&self, name: &str) -> Option<String> {
        let text = self.child(name)?.text.trim();
        if text.is_empty() {
            None
        } else {
            Some(collapse_ws(text))
        }
    }
}

fn collapse_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for word in s.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

fn unescape_xml(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

fn parse_xml_document(xml: &str) -> Result<XmlNode> {
    let bytes = xml.as_bytes();
    let mut i = 0usize;
    let mut stack: Vec<XmlNode> = Vec::new();
    let mut root: Option<XmlNode> = None;

    while i < bytes.len() {
        if bytes[i] == b'<' {
            if xml[i..].starts_with("<!--") {
                let end = xml[i + 4..]
                    .find("-->")
                    .ok_or_else(|| Error("Unterminated XML comment in SVD".into()))?;
                i += 4 + end + 3;
                continue;
            }
            if xml[i..].starts_with("<?") {
                let end = xml[i + 2..].find("?>").ok_or_else(|| {
                    Error("Unterminated XML processing instruction in SVD".into())
                })?;
                i += 2 + end + 2;
                continue;
            }
            if xml[i..].starts_with("<![CDATA[") {
                let end = xml[i + 9..]
                    .find("]]>")
                    .ok_or_else(|| Error("Unterminated CDATA in SVD".into()))?;
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(&xml[i + 9..i + 9 + end]);
                }
                i += 9 + end + 3;
                continue;
            }
            if xml[i..].starts_with("<!") {
                // Reject DOCTYPE entity definitions cleanly or skip simple declarations without expanding entities.
                let end = xml[i + 2..]
                    .find('>')
                    .ok_or_else(|| Error("Unterminated XML declaration in SVD".into()))?;
                i += 2 + end + 1;
                continue;
            }
            let close_offset = find_tag_end(&xml[i + 1..])
                .ok_or_else(|| Error("Malformed XML tag in SVD".into()))?;
            let raw_tag = xml[i + 1..i + 1 + close_offset].trim();
            i += 1 + close_offset + 1;

            if let Some(closing) = raw_tag.strip_prefix('/') {
                let closing_name = closing.trim();
                let node = stack.pop().ok_or_else(|| {
                    Error(format!("Unexpected closing tag </{closing_name}> in SVD"))
                })?;
                if node.tag != closing_name {
                    return Err(Error(format!(
                        "Mismatched SVD closing tag: expected </{}>, got </{closing_name}>",
                        node.tag
                    )));
                }
                attach_node(node, &mut stack, &mut root)?;
            } else {
                let self_closing = raw_tag.ends_with('/');
                let body = raw_tag.strip_suffix('/').unwrap_or(raw_tag).trim();
                let (tag, attrs) = parse_open_tag(body)?;
                if tag.is_empty() {
                    return Err(Error("Empty XML tag in SVD".into()));
                }
                let node = XmlNode {
                    tag,
                    attrs,
                    text: String::new(),
                    children: Vec::new(),
                };
                if self_closing {
                    attach_node(node, &mut stack, &mut root)?;
                } else {
                    if stack.len() >= MAX_XML_DEPTH {
                        return Err(Error("SVD XML nesting exceeds 64 levels".into()));
                    }
                    stack.push(node);
                }
            }
        } else {
            let next_lt = xml[i..].find('<').unwrap_or(xml.len() - i);
            let text_chunk = &xml[i..i + next_lt];
            if let Some(top) = stack.last_mut() {
                if !text_chunk.trim().is_empty() || !top.text.is_empty() {
                    top.text.push_str(&unescape_xml(text_chunk));
                }
            }
            i += next_lt;
        }
    }

    if let Some(unclosed) = stack.last() {
        return Err(Error(format!("Unclosed SVD XML tag <{}>", unclosed.tag)));
    }
    root.ok_or_else(|| Error("Empty SVD XML document".into()))
}

fn attach_node(node: XmlNode, stack: &mut [XmlNode], root: &mut Option<XmlNode>) -> Result<()> {
    if let Some(parent) = stack.last_mut() {
        parent.children.push(node);
        Ok(())
    } else if root.is_none() {
        *root = Some(node);
        Ok(())
    } else {
        Err(Error("Multiple root XML elements in SVD".into()))
    }
}

fn find_tag_end(s: &str) -> Option<usize> {
    let mut quote: Option<u8> = None;
    for (idx, b) in s.bytes().enumerate() {
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return Some(idx),
            None => {}
        }
    }
    None
}

fn parse_open_tag(body: &str) -> Result<(String, Vec<(String, String)>)> {
    let bytes = body.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    let tag = body[..i].to_string();
    let mut attrs = Vec::new();
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let key_start = i;
        while i < bytes.len() && bytes[i] != b'=' && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let key = body[key_start..i].trim().to_string();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            attrs.push((key, String::new()));
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            return Err(Error("Malformed XML attribute in SVD".into()));
        }
        let q = bytes[i];
        if q != b'"' && q != b'\'' {
            let v_start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            attrs.push((key, unescape_xml(&body[v_start..i])));
            continue;
        }
        i += 1;
        let v_start = i;
        while i < bytes.len() && bytes[i] != q {
            i += 1;
        }
        if i >= bytes.len() {
            return Err(Error("Unterminated XML attribute quote in SVD".into()));
        }
        attrs.push((key, unescape_xml(&body[v_start..i])));
        i += 1;
    }
    Ok((tag, attrs))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_SVD: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<!-- Sample STM32-like CMSIS-SVD fragment -->
<device schemaVersion="1.1">
  <name>STM32F407</name>
  <version>1.0</version>
  <description>Arm Cortex-M4 MCU</description>
  <addressUnitBits>8</addressUnitBits>
  <width>32</width>
  <peripherals>
    <peripheral>
      <name>GPIOA</name>
      <description>General-purpose I/O</description>
      <baseAddress>0x40020000</baseAddress>
      <addressBlock>
        <offset>0x0</offset>
        <size>0x400</size>
      </addressBlock>
      <registers>
        <register>
          <name>MODER</name>
          <description>GPIO port mode register</description>
          <addressOffset>0x00</addressOffset>
          <size>32</size>
          <access>read-write</access>
          <resetValue>0xA8000000</resetValue>
          <fields>
            <field>
              <name>MODER0</name>
              <description>Port A pin 0 mode</description>
              <bitRange>[1:0]</bitRange>
            </field>
            <field>
              <name>MODER5</name>
              <description>Port A pin 5 mode</description>
              <bitOffset>10</bitOffset>
              <bitWidth>2</bitWidth>
            </field>
            <field>
              <name>MODER15</name>
              <lsb>30</lsb>
              <msb>31</msb>
            </field>
          </fields>
        </register>
      </registers>
    </peripheral>
    <peripheral derivedFrom="GPIOA">
      <name>GPIOB</name>
      <baseAddress>0x40020400</baseAddress>
    </peripheral>
  </peripherals>
</device>"#;

    #[test]
    fn parses_peripherals_derived_from_and_decodes_fields() {
        let dev = SvdDevice::parse(SAMPLE_SVD).unwrap();
        assert_eq!(dev.name, "STM32F407");
        assert_eq!(dev.peripherals.len(), 2);

        let gpiob = dev.find_peripheral("gpiob").unwrap();
        assert_eq!(gpiob.base_address, 0x4002_0400);
        assert_eq!(gpiob.size, Some(0x400));
        assert_eq!(gpiob.registers.len(), 1);
        assert_eq!(gpiob.registers[0].name, "MODER");

        let hit = dev.lookup_address(0x4002_0400).unwrap();
        assert_eq!(hit.peripheral, "GPIOB");
        assert_eq!(hit.register, "MODER");

        let matches = dev.find_register("gpioa.moder");
        assert_eq!(matches.len(), 1);
        let decoded = dev.peripherals[0].registers[0].decode(0x8000_0402);
        assert_eq!(decoded[0].name, "MODER0");
        assert_eq!(decoded[0].value, 2);
        assert_eq!(decoded[1].name, "MODER5");
        assert_eq!(decoded[1].value, 1);
        assert_eq!(decoded[2].name, "MODER15");
        assert_eq!(decoded[2].value, 2);
    }

    #[test]
    fn rejects_malformed_and_excessive_nesting() {
        assert!(SvdDevice::parse("<device><broken></device>").is_err());
        assert!(SvdDevice::parse("<device><!-- unclosed").is_err());
        assert!(SvdDevice::parse("<device attr=\"unterminated></device>").is_err());
        let deep = format!(
            "{}ok{}",
            "<n>".repeat(MAX_XML_DEPTH + 2),
            "</n>".repeat(MAX_XML_DEPTH + 2)
        );
        assert!(SvdDevice::parse(&deep).is_err());
    }

    #[test]
    fn decode_address_and_cyclic_derived_from_are_safe() {
        let dev = SvdDevice::parse(SAMPLE_SVD).unwrap();
        let (m, fields) = dev.decode_address(0x4002_0400, 0x8000_0402).unwrap();
        assert_eq!(m.peripheral, "GPIOB");
        assert_eq!(fields[0].value, 2);
        assert_eq!(fields[1].value, 1);

        let cyclic = r#"<device><name>CYC</name><peripherals>
            <peripheral derivedFrom="B"><name>A</name><baseAddress>0x1000</baseAddress></peripheral>
            <peripheral derivedFrom="A"><name>B</name><baseAddress>0x2000</baseAddress></peripheral>
        </peripherals></device>"#;
        let parsed = SvdDevice::parse(cyclic).unwrap();
        assert_eq!(parsed.peripherals.len(), 2);
        assert!(parsed.peripherals[0].registers.is_empty());
    }
}
