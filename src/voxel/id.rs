use std::{collections::BTreeMap, fmt, str::FromStr};

use serde::{Deserialize, Deserializer, Serialize};

/// Stable semantic identifier. Unlike a palette index, this value never depends on load order.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct NamespacedId {
    namespace: String,
    path: String,
}

impl<'de> Deserialize<'de> for NamespacedId {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Components {
            namespace: String,
            path: String,
        }

        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Representation {
            Canonical(String),
            Components(Components),
        }

        match Representation::deserialize(deserializer)? {
            Representation::Canonical(value) => {
                Self::parse(&value).map_err(serde::de::Error::custom)
            }
            Representation::Components(components) => {
                Self::new(&components.namespace, &components.path)
                    .map_err(serde::de::Error::custom)
            }
        }
    }
}

impl NamespacedId {
    pub fn new(namespace: &str, path: &str) -> Result<Self, String> {
        let namespace = canonical_component(namespace, ComponentKind::Namespace)?;
        let path = canonical_component(path, ComponentKind::Path)?;
        Ok(Self { namespace, path })
    }

    pub fn parse(value: &str) -> Result<Self, String> {
        let (namespace, path) = value
            .split_once(':')
            .ok_or_else(|| format!("identifier '{value}' must include a namespace"))?;
        if path.contains(':') {
            return Err(format!(
                "identifier '{value}' contains more than one namespace separator"
            ));
        }
        Self::new(namespace, path)
    }

    pub fn namespace(&self) -> &str {
        &self.namespace
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn canonicalized(&self) -> Result<Self, String> {
        Self::new(&self.namespace, &self.path)
    }
}

impl fmt::Display for NamespacedId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}:{}", self.namespace, self.path)
    }
}

impl FromStr for NamespacedId {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlockStateKey {
    pub block_id: NamespacedId,
    #[serde(default)]
    pub properties: BTreeMap<String, String>,
}

impl BlockStateKey {
    pub fn new(
        block_id: NamespacedId,
        properties: impl IntoIterator<Item = (String, String)>,
    ) -> Result<Self, String> {
        let block_id = block_id.canonicalized()?;
        let mut canonical = BTreeMap::new();
        for (key, value) in properties {
            let key = canonical_component(&key, ComponentKind::Property)?;
            let value = canonical_component(&value, ComponentKind::Value)?;
            if canonical.insert(key.clone(), value).is_some() {
                return Err(format!(
                    "duplicate block-state property '{key}' after canonicalization"
                ));
            }
        }
        Ok(Self {
            block_id,
            properties: canonical,
        })
    }

    pub fn simple(block_id: &str) -> Result<Self, String> {
        Ok(Self {
            block_id: NamespacedId::parse(block_id)?,
            properties: BTreeMap::new(),
        })
    }

    pub fn air() -> Self {
        Self {
            block_id: NamespacedId::new("minecraft", "air")
                .expect("the built-in air identifier is valid"),
            properties: BTreeMap::new(),
        }
    }

    pub fn is_air(&self) -> bool {
        self.block_id.namespace() == "minecraft"
            && self.block_id.path() == "air"
            && self.properties.is_empty()
    }

    pub fn canonicalized(&self) -> Result<Self, String> {
        Self::new(
            self.block_id.canonicalized()?,
            self.properties.clone().into_iter(),
        )
    }

    pub fn property(&self, name: &str) -> Option<&str> {
        self.properties.get(name).map(String::as_str)
    }
}

#[derive(Clone, Copy)]
enum ComponentKind {
    Namespace,
    Path,
    Property,
    Value,
}

fn canonical_component(value: &str, kind: ComponentKind) -> Result<String, String> {
    if value.is_empty() || value.trim() != value {
        return Err(
            "identifier components must be non-empty and have no surrounding whitespace".to_owned(),
        );
    }

    let value = value.to_ascii_lowercase();
    let valid = value.bytes().all(|byte| match kind {
        ComponentKind::Namespace => {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'.' | b'-')
        }
        ComponentKind::Path => {
            byte.is_ascii_lowercase()
                || byte.is_ascii_digit()
                || matches!(byte, b'_' | b'.' | b'-' | b'/')
        }
        ComponentKind::Property => {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_'
        }
        ComponentKind::Value => {
            byte.is_ascii_lowercase()
                || byte.is_ascii_digit()
                || matches!(byte, b'_' | b'.' | b'-' | b'/')
        }
    });
    if !valid {
        return Err(format!("invalid identifier component '{value}'"));
    }
    if matches!(kind, ComponentKind::Path)
        && (value.starts_with('/')
            || value.ends_with('/')
            || value.contains("//")
            || value
                .split('/')
                .any(|segment| matches!(segment, "." | "..")))
    {
        return Err(format!("invalid namespaced path '{value}'"));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::{BlockStateKey, NamespacedId};

    #[test]
    fn namespaced_ids_are_stable_and_case_canonicalized() {
        let id = NamespacedId::parse("Minecraft:Oak_Log").unwrap();
        assert_eq!(id.to_string(), "minecraft:oak_log");
        assert_eq!(id.namespace(), "minecraft");
        assert_eq!(id.path(), "oak_log");
        assert!(NamespacedId::parse("oak_log").is_err());
        assert!(NamespacedId::parse("minecraft:a:b").is_err());
        assert!(NamespacedId::parse("minecraft:../stone").is_err());
    }

    #[test]
    fn namespaced_ids_deserialize_from_canonical_strings_and_legacy_components() {
        let from_string: NamespacedId =
            serde_json::from_str(r#""Minecraft:Oak_Log""#).unwrap();
        let from_components: NamespacedId = serde_json::from_str(
            r#"{"namespace":"Minecraft","path":"Oak_Log"}"#,
        )
        .unwrap();

        assert_eq!(from_string.to_string(), "minecraft:oak_log");
        assert_eq!(from_components, from_string);
        assert_eq!(
            serde_json::to_value(&from_string).unwrap(),
            serde_json::json!({"namespace":"minecraft","path":"oak_log"})
        );
        assert!(serde_json::from_str::<NamespacedId>(r#""minecraft:../stone""#).is_err());
    }

    #[test]
    fn block_state_properties_are_canonical_and_ordered() {
        let key = BlockStateKey::new(
            NamespacedId::parse("minecraft:oak_log").unwrap(),
            [
                ("Axis".to_owned(), "X".to_owned()),
                ("waterlogged".to_owned(), "FALSE".to_owned()),
            ],
        )
        .unwrap();
        assert_eq!(
            key.properties
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["axis", "waterlogged"]
        );
        assert_eq!(key.property("axis"), Some("x"));
        assert_eq!(key.property("waterlogged"), Some("false"));
    }

    #[test]
    fn canonicalization_rejects_whitespace_and_duplicate_keys() {
        assert!(
            BlockStateKey::new(
                NamespacedId::parse("minecraft:stone").unwrap(),
                [("axis".to_owned(), " x".to_owned())],
            )
            .is_err()
        );
        assert!(
            BlockStateKey::new(
                NamespacedId::parse("minecraft:stone").unwrap(),
                [
                    ("Axis".to_owned(), "x".to_owned()),
                    ("axis".to_owned(), "y".to_owned()),
                ],
            )
            .is_err()
        );
    }
}
