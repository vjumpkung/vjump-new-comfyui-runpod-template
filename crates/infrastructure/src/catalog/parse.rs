use std::fmt;

use domain::acquisition::Category;
use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{self, MapAccess, SeqAccess, Visitor},
};
use serde_json::Value;

use super::{
    CatalogError, INDEX_LIMIT, InvalidItem, LIST_LIMIT, Pack, PackCategory, ResourceItem,
    ResourceList, http_url, url_id,
};

const MAX_ITEMS: usize = 2_000;

#[derive(Clone, Default)]
pub(super) struct Index {
    pub(super) categories: Vec<PackCategory>,
    pub(super) warnings: u32,
}

impl Serialize for Index {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(
            self.categories
                .iter()
                .map(|category| (&category.name, PackArray(&category.packs))),
        )
    }
}

struct PackArray<'a>(&'a [Pack]);

#[derive(Serialize)]
struct PackEntry<'a> {
    name: &'a str,
    url: &'a str,
}

impl Serialize for PackArray<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.0.iter().map(|pack| PackEntry {
            name: &pack.name,
            url: &pack.url,
        }))
    }
}

impl<'de> Deserialize<'de> for Index {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(IndexVisitor)
    }
}

#[derive(Deserialize)]
struct RawPack {
    name: String,
    url: String,
}

pub(super) fn index(input: &[u8]) -> Result<Index, CatalogError> {
    if input.len() > INDEX_LIMIT {
        return Err(CatalogError::TooLarge);
    }
    let mut de = serde_json::Deserializer::from_slice(input);
    let index = de
        .deserialize_map(IndexVisitor)
        .map_err(|_| CatalogError::InvalidJson)?;
    de.end().map_err(|_| CatalogError::InvalidJson)?;
    Ok(index)
}

struct IndexVisitor;

impl<'de> Visitor<'de> for IndexVisitor {
    type Value = Index;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("an ordered map of category names to pack arrays")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Index, A::Error> {
        let mut index = Index::default();
        while let Some((name, entries)) = map.next_entry::<String, Vec<Value>>()? {
            let mut packs = Vec::new();
            for entry in entries {
                if let Ok(raw) = serde_json::from_value::<RawPack>(entry)
                    && !raw.name.trim().is_empty()
                    && http_url(&raw.url).is_some()
                {
                    packs.push(Pack {
                        id: url_id(&raw.url),
                        name: raw.name,
                        url: raw.url,
                    });
                } else {
                    index.warnings += 1;
                }
            }
            index.categories.push(PackCategory { name, packs });
        }
        Ok(index)
    }
}

/// Parses the shared pack and import format, retaining the original indices of bad entries.
pub fn parse_resource_list(input: &[u8]) -> Result<ResourceList, CatalogError> {
    if input.len() > LIST_LIMIT {
        return Err(CatalogError::TooLarge);
    }
    let mut exceeded = false;
    let mut de = serde_json::Deserializer::from_slice(input);
    let parsed = de.deserialize_seq(ListVisitor(&mut exceeded));
    if exceeded {
        return Err(CatalogError::TooManyItems);
    }
    let list = parsed.map_err(|_| CatalogError::InvalidJson)?;
    de.end().map_err(|_| CatalogError::InvalidJson)?;
    Ok(list)
}

struct ListVisitor<'a>(&'a mut bool);

impl<'de> Visitor<'de> for ListVisitor<'_> {
    type Value = ResourceList;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("an array of resource items")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<ResourceList, A::Error> {
        let mut list = ResourceList {
            items: Vec::new(),
            invalid: Vec::new(),
        };
        for index in 0..MAX_ITEMS {
            let Some(entry) = seq.next_element()? else {
                return Ok(list);
            };
            match resource_item(entry) {
                Ok(item) => list.items.push(item),
                Err(reason) => list.invalid.push(InvalidItem {
                    index,
                    reason: reason.to_owned(),
                }),
            }
        }
        if seq.next_element::<de::IgnoredAny>()?.is_some() {
            *self.0 = true;
            return Err(de::Error::custom("too many resource items"));
        }
        Ok(list)
    }
}

fn resource_item(entry: Value) -> Result<ResourceItem, &'static str> {
    let item = serde_json::from_value::<ResourceItem>(entry)
        .map_err(|_| "Expected string fields name, url and type")?;
    if item.name.trim().is_empty() {
        return Err("The item name is empty");
    }
    if http_url(&item.url).is_none() {
        return Err("The item URL must be HTTP or HTTPS without userinfo");
    }
    if Category::new(item.category.as_str()).is_err() {
        return Err("The item category is invalid");
    }
    Ok(item)
}
