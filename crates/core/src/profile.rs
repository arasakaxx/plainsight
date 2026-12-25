//! What must be known of a kernel before its memory can be read: where its
//! symbols and its structures' fields are.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{Error, Result};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profile {
    /// What the kernel calls itself in `linux_banner`, whole.
    pub banner: String,
    /// The sha256 of the image virtax ships that this profile describes.
    pub image_sha256: String,
    /// How the numbers were got.
    pub source: String,
    /// Link-time addresses.
    pub symbols: BTreeMap<String, Hex>,
    /// Sizes and field offsets in bytes, by `struct` and then by field.
    pub types: BTreeMap<String, Type>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Type {
    pub size: u64,
    pub fields: BTreeMap<String, u64>,
}

/// An address, written in hexadecimal: JSON's numbers lose the low bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hex(pub u64);

impl Serialize for Hex {
    fn serialize<S: serde::Serializer>(&self, to: S) -> std::result::Result<S::Ok, S::Error> {
        to.serialize_str(&format!("{:#x}", self.0))
    }
}

impl<'de> Deserialize<'de> for Hex {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> std::result::Result<Self, D::Error> {
        let text = String::deserialize(from)?;
        text.strip_prefix("0x")
            .and_then(|digits| u64::from_str_radix(digits, 16).ok())
            .map(Self)
            .ok_or_else(|| serde::de::Error::custom("not a hexadecimal number"))
    }
}

impl Profile {
    pub fn parse(json: &str) -> Result<Self> {
        serde_json::from_str(json).map_err(|error| Error::Profile(format!("the profile cannot be read: {error}")))
    }

    pub fn symbol(&self, name: &str) -> Result<u64> {
        self.symbols.get(name).map(|at| at.0).ok_or_else(|| Error::Profile(format!("the profile has no symbol {name}")))
    }

    pub fn field(&self, of: &str, name: &str) -> Result<u64> {
        self.types
            .get(of)
            .and_then(|of| of.fields.get(name))
            .copied()
            .ok_or_else(|| Error::Profile(format!("the profile has no field {of}.{name}")))
    }
}
