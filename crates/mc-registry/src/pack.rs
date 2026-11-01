use crate::{CORE_PACK, Error, FeatureSet, KnownPack, ResourceSource, Result};
use regex::Regex;
use std::{collections::BTreeSet, path::Path, sync::Arc};
struct Layer {
    source: Arc<dyn ResourceSource>,
    prefix: String,
    filters: Vec<(Regex, Regex)>,
    /// Vanilla known pack this layer is, if any (`Pack.getKnownPackInfo`).
    known: Option<KnownPack>,
}
/// Increasing-priority pack layers. Tag stacks retain all surviving definitions.
#[derive(Default)]
pub struct PackStack {
    layers: Vec<Layer>,
    warnings: Vec<String>,
}
impl PackStack {
    pub fn new(vanilla: Arc<dyn ResourceSource>) -> Self {
        Self {
            layers: vec![Layer {
                source: vanilla,
                prefix: String::new(),
                filters: vec![],
                known: Some(CORE_PACK),
            }],
            warnings: vec![],
        }
    }
    /// What vanilla would have logged while building the stack (incompatible pack formats,
    /// ignored overlay entries, missing or skipped packs).
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }
    pub(crate) fn warn(&mut self, w: String) {
        self.warnings.push(w);
    }
    pub(crate) fn push_vanilla(&mut self, vanilla: Arc<dyn ResourceSource>) {
        self.layers.push(Layer { source: vanilla, prefix: String::new(), filters: vec![], known: Some(CORE_PACK) });
    }
    /// Add a data pack (world pack or built-in feature pack) on top. `features` in its
    /// `pack.mcmeta` are accepted here (selection is the caller's concern, see
    /// [`crate::PackRepository`]); unknown feature ids or invalid metadata invalidate the pack.
    /// Packs made for another data format load like in vanilla (recorded in [`PackStack::warnings`]).
    pub fn push(&mut self, source: Arc<dyn ResourceSource>) -> Result<()> {
        self.push_known(source, None)
    }
    pub(crate) fn push_known(&mut self, source: Arc<dyn ResourceSource>, known: Option<KnownPack>) -> Result<()> {
        let meta = parse_meta(source.as_ref())?;
        self.warnings.extend(meta.warnings);
        let mut prefixes = vec![String::new()];
        prefixes.extend(meta.overlays);
        self.layers.push(Layer {
            source: Arc::new(OverlaySource { source, prefixes }),
            prefix: String::new(),
            filters: meta.filters,
            known,
        });
        Ok(())
    }
    /// Known packs of all layers (what the server offers in `clientbound select known packs`).
    pub fn known_packs(&self) -> Vec<KnownPack> {
        let mut out: Vec<KnownPack> = Vec::new();
        for l in &self.layers {
            if let Some(k) = &l.known
                && !out.contains(k) {
                    out.push(k.clone());
                }
        }
        out
    }
    /// Enabled IDs are level.dat DataPacks.Enabled order, e.g. `vanilla`, `trade_rebalance`
    /// (built-in feature pack of the vanilla jar), `file/example.zip` (world pack).
    ///
    /// vanilla: `MinecraftServer.configurePackRepository` (existing world): enabled packs that
    /// exist are kept in order (also when listed in `disabled`), missing ones are skipped with a
    /// warning, new world packs in neither list are enabled automatically, and `vanilla` is
    /// always the lowest layer. The feature set is the one the enabled packs request (use
    /// [`crate::PackRepository::configure`] with level.dat's `enabled_features` for exact
    /// feature-based selection).
    pub fn from_world(
        vanilla: Arc<dyn ResourceSource>,
        world: &Path,
        enabled: &[String],
        disabled: &[String],
    ) -> Result<Self> {
        let mut repo = crate::PackRepository::new(vanilla, Some(&world.join("datapacks")))?;
        let features = enabled
            .iter()
            .filter_map(|id| repo.available(id))
            .fold(FeatureSet::VANILLA, |acc, p| acc.join(p.requested_features));
        let mut missing = Vec::new();
        for id in enabled {
            if !repo.is_available(id) {
                missing.push(format!("Missing data pack {id}"));
            }
        }
        let cfg = crate::WorldDataConfig { enabled: enabled.to_vec(), disabled: disabled.to_vec(), features };
        let cfg = repo.configure(&cfg, false, false);
        let mut stack = repo.build_stack()?;
        for w in missing {
            stack.warn(w);
        }
        for id in &cfg.enabled {
            if !enabled.contains(id) {
                stack.warn(format!("Found new data pack {id}, loading it automatically"));
            }
        }
        Ok(stack)
    }
}
impl ResourceSource for PackStack {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.read_stack(path).pop()
    }
    fn read_stack(&self, path: &str) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        for layer in &self.layers {
            if let Some((ns, rel)) = path.strip_prefix("data/").and_then(|p| p.split_once('/'))
                && layer
                    .filters
                    .iter()
                    .any(|(n, p)| n.is_match(ns) && p.is_match(rel))
            {
                out.clear();
            }
            if let Some(bytes) = layer.source.read(&format!("{}{path}", layer.prefix)) {
                out.push(bytes);
            }
        }
        out
    }
    fn known_pack(&self, path: &str) -> Option<KnownPack> {
        // the topmost layer providing the resource decides (a pack override replaces the entry)
        self.layers
            .iter()
            .rev()
            .find(|l| l.source.read(&format!("{}{path}", l.prefix)).is_some())
            .and_then(|l| l.known.clone())
    }
    fn list(&self, prefix: &str) -> Vec<String> {
        let mut paths = BTreeSet::new();
        for layer in &self.layers {
            for path in layer.source.list(&format!("{}{prefix}", layer.prefix)) {
                if let Some(p) = path.strip_prefix(&layer.prefix) {
                    paths.insert(p.to_owned());
                }
            }
        }
        paths
            .into_iter()
            .filter(|p| self.read(p).is_some())
            .collect()
    }
}

/// `PackFormat` (major, minor) as compared by vanilla.
pub type PackFormat = (u32, u32);
/// 26.3 data pack format (`SharedConstants.getCurrentVersion().packVersion(SERVER_DATA)`).
pub const DATA_PACK_FORMAT: PackFormat = (121, 0);
/// vanilla: `PackFormat.lastPreMinorVersion(SERVER_DATA)`.
const LAST_PRE_MINOR: u32 = 81;

/// vanilla: `PackCompatibility`. Only informational: the server loads incompatible packs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackCompatibility {
    TooOld,
    TooNew,
    /// `pack` section only parsed with the fallback codec (description only).
    Unknown,
    Compatible,
}
impl PackCompatibility {
    /// vanilla: `PackCompatibility.forVersion`.
    pub fn for_range(range: (PackFormat, PackFormat), current: PackFormat) -> Self {
        if range.0.0 == u32::MAX {
            PackCompatibility::Unknown
        } else if range.1 < current {
            PackCompatibility::TooOld
        } else if current < range.0 {
            PackCompatibility::TooNew
        } else {
            PackCompatibility::Compatible
        }
    }
}

pub(crate) struct ParsedMeta {
    pub compatible: bool,
    pub compatibility: PackCompatibility,
    pub features: FeatureSet,
    pub filters: Vec<(Regex, Regex)>,
    pub overlays: Vec<String>,
    /// What vanilla would log while reading the metadata.
    pub warnings: Vec<String>,
}

/// `Codec.INT` through `JsonOps` (numbers truncate, booleans are 1/0).
fn json_int(v: &serde_json::Value) -> Option<i64> {
    if let Some(i) = v.as_i64() {
        return Some(i.clamp(i32::MIN as i64, i32::MAX as i64));
    }
    if let Some(f) = v.as_f64() {
        return Some(if f.is_nan() { 0 } else { f.trunc().clamp(i32::MIN as f64, i32::MAX as f64) as i64 });
    }
    v.as_bool().map(i64::from)
}
fn non_negative(v: &serde_json::Value) -> std::result::Result<u32, String> {
    match json_int(v) {
        Some(n) if n >= 0 => Ok(n as u32),
        Some(n) => Err(format!("Value must be non-negative: {n}")),
        None => Err(format!("Not a number: {v}")),
    }
}
/// `PackFormat.fullCodec(defaultMinor)`: `n`, `[major]` or `[major, minor, ...]` (1..=256 ints).
fn pack_format(v: &serde_json::Value, default_minor: u32) -> std::result::Result<PackFormat, String> {
    match v.as_array() {
        Some(a) if a.is_empty() || a.len() > 256 => Err("pack format list must have 1 to 256 elements".into()),
        Some(a) => {
            let ints = a.iter().map(non_negative).collect::<std::result::Result<Vec<_>, _>>()?;
            Ok((ints[0], ints.get(1).copied().unwrap_or(default_minor)))
        }
        None => Ok((non_negative(v)?, default_minor)),
    }
}
/// `InclusiveRange.codec(Codec.INT)` (`ExtraCodecs.intervalCodec`): `n`, `[min, max]` or
/// `{min_inclusive, max_inclusive}`.
fn int_range(v: &serde_json::Value) -> std::result::Result<(i64, i64), String> {
    let int = |v: &serde_json::Value| json_int(v).ok_or_else(|| format!("Not a number: {v}"));
    let (a, b) = if let Some(arr) = v.as_array() {
        if arr.len() != 2 {
            return Err(format!("Input is not a list of 2 elements: {v}"));
        }
        (int(&arr[0])?, int(&arr[1])?)
    } else if let Some(o) = v.as_object() {
        let get = |k: &str| o.get(k).ok_or_else(|| format!("No key {k}")).and_then(int);
        (get("min_inclusive")?, get("max_inclusive")?)
    } else {
        let n = int(v)?;
        (n, n)
    };
    if a > b {
        return Err("min_inclusive must be less than or equal to max_inclusive".into());
    }
    Ok((a, b))
}

/// `PackFormat.IntermediaryFormat` of a `pack` section or an overlay entry.
#[derive(Default)]
struct Intermediary {
    min: Option<PackFormat>,
    max: Option<PackFormat>,
    format: Option<i64>,
    supported: Option<(i64, i64)>,
}
impl Intermediary {
    fn parse(v: &serde_json::Value, overlay: bool) -> std::result::Result<Self, String> {
        let field = |k: &str| v.get(k).filter(|x| !x.is_null());
        let min = field("min_format").map(|x| pack_format(x, 0)).transpose()?;
        let max = field("max_format").map(|x| pack_format(x, u32::MAX)).transpose()?;
        let supported = field(if overlay { "formats" } else { "supported_formats" }).map(int_range).transpose()?;
        let format = if overlay {
            min.map(|m| m.0 as i64)
        } else {
            field("pack_format").map(|x| json_int(x).ok_or_else(|| format!("Not a number: {x}"))).transpose()?
        };
        Ok(Self { min, max, format, supported })
    }
    fn effective_min_major(&self) -> i64 {
        match (self.min, self.supported) {
            (Some(m), Some(s)) => (m.0 as i64).min(s.0),
            (Some(m), None) => m.0 as i64,
            (None, Some(s)) => s.0,
            (None, None) => i32::MAX as i64,
        }
    }
    fn check_main(&self, min: i64, max: i64) -> std::result::Result<(), String> {
        let main = self.format.unwrap_or(0);
        if main < min || main > max {
            return Err(format!("Pack declared support for versions {min} to {max} but declared main format is {main}"));
        }
        if main < 15 {
            return Err("Multi-version packs cannot support minimum version of less than 15".into());
        }
        Ok(())
    }
    /// vanilla: `IntermediaryFormat.validate`.
    fn validate(&self, has_pack_format: bool, require_old: bool, ctx: &str, old_name: &str) -> std::result::Result<(PackFormat, PackFormat), String> {
        let last = LAST_PRE_MINOR as i64;
        if self.min.is_some() != self.max.is_some() {
            return Err(format!("{ctx} missing field, must declare both min_format and max_format"));
        }
        if require_old && self.supported.is_none() {
            return Err(format!("{ctx} missing required field {old_name}"));
        }
        if let (Some(min), Some(max)) = (self.min, self.max) {
            let (major_min, major_max) = (min.0 as i64, max.0 as i64);
            if min > max {
                return Err(format!("{ctx} min_format is greater than max_format"));
            }
            if major_min > last && !require_old {
                if self.supported.is_some() {
                    return Err(format!("{ctx} key {old_name} is deprecated starting from pack format {}", last + 1));
                }
                if has_pack_format && self.format.is_some() {
                    self.check_main(major_min, major_max)?;
                }
            } else if let Some((smin, smax)) = self.supported {
                if smin != major_min {
                    return Err(format!("{ctx} version declaration mismatch between {old_name} and min_format"));
                }
                if smax != major_max && smax != last {
                    return Err(format!("{ctx} version declaration mismatch between {old_name} and max_format"));
                }
                if has_pack_format {
                    if self.format.is_some() {
                        self.check_main(major_min, major_max)?;
                    } else {
                        return Err(format!("{ctx} declares support for formats up to {last} and requires a pack_format field"));
                    }
                }
            } else {
                return Err(format!("{ctx} declares support for format {major_min} and requires a {old_name} field"));
            }
            return Ok((min, max));
        }
        if let Some((smin, smax)) = self.supported {
            if smax > last {
                return Err(format!("{ctx} declares support for version newer than {last}, but is missing mandatory fields min_format and max_format"));
            }
            if has_pack_format {
                if self.format.is_some() {
                    self.check_main(smin, smax)?;
                } else {
                    return Err(format!("{ctx} declares support for formats up to {last} and requires a pack_format field"));
                }
            }
            let to = |n: i64| (n.max(0) as u32, 0);
            return Ok((to(smin), to(smax)));
        }
        if has_pack_format && let Some(main) = self.format {
            if main > last {
                return Err(format!("{ctx} declares support for version newer than {last}, but is missing mandatory fields min_format and max_format"));
            }
            let f = (main.max(0) as u32, 0);
            return Ok((f, f));
        }
        Err(format!("{ctx} could not be parsed, missing format version information"))
    }
}
fn in_range(r: (PackFormat, PackFormat), v: PackFormat) -> bool {
    r.0 <= v && v <= r.1
}
/// `ComponentSerialization.CODEC` accepts a string, a list or an object.
fn valid_description(v: Option<&serde_json::Value>) -> bool {
    matches!(v, Some(serde_json::Value::String(_) | serde_json::Value::Array(_) | serde_json::Value::Object(_)))
}

/// Parse `pack.mcmeta` like vanilla `Pack.readPackMetadata` (+ `PackMetadataSection`,
/// `FeatureFlagsMetadataSection`, `OverlayMetadataSection`, `ResourceFilterSection`):
/// - no `pack` section, or neither the full nor the fallback (description-only) `pack` codec
///   parses: the pack is skipped (`Err`);
/// - invalid format information: fallback codec, compatibility `Unknown` (pack still loads);
/// - a pack for another format loads with `TooOld`/`TooNew` (vanilla only shows it in the UI);
/// - an invalid `features` or `overlays` section skips the pack; overlay entries without format
///   information are ignored with a warning; directories match `[-_a-zA-Z0-9.]+`.
pub(crate) fn parse_meta(source: &dyn ResourceSource) -> Result<ParsedMeta> {
    let meta = source.read_json("pack.mcmeta").ok_or_else(|| Error("missing/invalid pack.mcmeta".into()))?;
    let mut warnings = Vec::new();
    let pack = meta.get("pack").filter(|p| p.is_object()).ok_or_else(|| Error("Missing metadata in pack".into()))?;
    let full = Intermediary::parse(pack, false)
        .and_then(|f| f.validate(true, false, "Pack", "supported_formats"))
        .and_then(|r| if valid_description(pack.get("description")) { Ok(r) } else { Err("missing description".into()) });
    let range = match full {
        Ok(r) => r,
        Err(e) => {
            if !valid_description(pack.get("description")) {
                return Err(Error(format!("invalid pack metadata: {e}")));
            }
            warnings.push(format!("Error reading pack metadata, attempting fallback type: {e}"));
            ((u32::MAX, 0), (u32::MAX, 0))
        }
    };
    let compatibility = PackCompatibility::for_range(range, DATA_PACK_FORMAT);
    if compatibility != PackCompatibility::Compatible {
        warnings.push(format!("pack compatibility for data format 121.0: {compatibility:?}"));
    }
    let features = match meta.get("features") {
        None => FeatureSet::EMPTY,
        Some(f) => {
            let names: Vec<String> = f["enabled"]
                .as_array()
                .ok_or_else(|| Error("features.enabled must be a list".into()))?
                .iter()
                .map(|v| v.as_str().map(str::to_string).ok_or_else(|| Error("feature id must be a string".into())))
                .collect::<Result<_>>()?;
            FeatureSet::from_names(&names)?
        }
    };
    let mut filters = Vec::new();
    if let Some(blocks) = meta["filter"]["block"].as_array() {
        for b in blocks {
            let compile = |v: &serde_json::Value| {
                Regex::new(&format!("^(?:{})$", v.as_str().unwrap_or(".*"))).map_err(|e| Error(e.to_string()))
            };
            filters.push((compile(&b["namespace"])?, compile(&b["path"])?));
        }
    }
    let mut overlays = Vec::new();
    if let Some(section) = meta.get("overlays") {
        let entries = section["entries"].as_array().ok_or_else(|| Error("overlays: No key entries".into()))?;
        let mut parsed = Vec::new();
        for e in entries {
            let d = e["directory"].as_str().ok_or_else(|| Error("overlays: missing directory".into()))?;
            if d.is_empty() || !d.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c)) {
                return Err(Error(format!("{d} is not accepted directory name")));
            }
            parsed.push((d.to_string(), Intermediary::parse(e, true).map_err(Error)?));
        }
        // vanilla: PackFormat.validateHolderList
        let min_version = parsed.iter().map(|(_, f)| f.effective_min_major()).min().unwrap_or(i32::MAX as i64);
        for (d, f) in parsed {
            if f.min.is_none() && f.max.is_none() && f.supported.is_none() {
                warnings.push(format!("Unknown or broken overlay entry {d}"));
                continue;
            }
            let r = f
                .validate(false, min_version <= LAST_PRE_MINOR as i64, &format!("Overlay \"{d}\""), "formats")
                .map_err(Error)?;
            if in_range(r, DATA_PACK_FORMAT) {
                if d == "." || d == ".." {
                    // matches vanilla's pattern but would alias/escape the pack root
                    warnings.push(format!("overlay directory {d:?} ignored"));
                    continue;
                }
                overlays.push(format!("{d}/"));
            }
        }
    }
    Ok(ParsedMeta {
        compatible: compatibility == PackCompatibility::Compatible,
        compatibility,
        features,
        filters,
        overlays,
        warnings,
    })
}

// vanilla: CompositePackResources exposes one resource per path within a pack.
struct OverlaySource {
    source: Arc<dyn ResourceSource>,
    prefixes: Vec<String>,
}
impl ResourceSource for OverlaySource {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.prefixes
            .iter()
            .rev()
            .find_map(|p| self.source.read(&format!("{p}{path}")))
    }
    fn list(&self, prefix: &str) -> Vec<String> {
        let mut out = BTreeSet::new();
        for p in &self.prefixes {
            for path in self.source.list(&format!("{p}{prefix}")) {
                if let Some(path) = path.strip_prefix(p) {
                    out.insert(path.into());
                }
            }
        }
        out.into_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Meta(String);
    impl ResourceSource for Meta {
        fn read(&self, p: &str) -> Option<Vec<u8>> {
            (p == "pack.mcmeta").then(|| self.0.clone().into_bytes())
        }
        fn list(&self, _: &str) -> Vec<String> {
            vec![]
        }
    }
    fn meta(json: &str) -> Result<ParsedMeta> {
        parse_meta(&Meta(json.into()))
    }
    fn compat(pack: &str) -> PackCompatibility {
        meta(&format!(r#"{{"pack":{{"description":"d",{pack}}}}}"#)).unwrap().compatibility
    }
    /// vanilla PackFormat.IntermediaryFormat.validate / PackCompatibility.forVersion
    #[test]
    fn pack_formats_like_vanilla() {
        use PackCompatibility::*;
        assert_eq!(compat(r#""pack_format":48"#), TooOld);
        assert_eq!(compat(r#""min_format":121,"max_format":121"#), Compatible);
        assert_eq!(compat(r#""min_format":[121,0],"max_format":[121,5]"#), Compatible);
        assert_eq!(compat(r#""min_format":[121,1],"max_format":122"#), TooNew);
        assert_eq!(compat(r#""min_format":100,"max_format":121"#), Compatible);
        assert_eq!(compat(r#""min_format":90,"max_format":[120,3]"#), TooOld);
        // supported_formats up to 81 with a matching pack_format
        assert_eq!(compat(r#""pack_format":48,"supported_formats":[40,81]"#), TooOld);
        // invalid: fallback codec, still loads
        assert_eq!(compat(r#""pack_format":121"#), Unknown);
        assert_eq!(compat(r#""min_format":121"#), Unknown);
        assert_eq!(compat(r#""min_format":122,"max_format":121"#), Unknown);
        assert_eq!(compat(r#""min_format":121,"max_format":121,"supported_formats":[121,121]"#), Unknown);
        assert_eq!(compat(r#""supported_formats":[50,121]"#), Unknown);
        // no description, or no pack section: skipped
        assert!(meta(r#"{"pack":{"pack_format":48}}"#).is_err());
        assert!(meta(r#"{"other":{}}"#).is_err());
        assert!(meta(r#"{"pack":{"description":"d","pack_format":48},"features":{"enabled":["minecraft:nope"]}}"#).is_err());
    }
    #[test]
    fn overlays_like_vanilla() {
        let m = meta(r#"{"pack":{"description":"d","min_format":121,"max_format":121},"overlays":{"entries":[
            {"min_format":121,"max_format":121,"directory":"ov.1"},
            {"min_format":122,"max_format":122,"directory":"future"},
            {"directory":"broken"}]}}"#)
        .unwrap();
        assert_eq!(m.overlays, ["ov.1/"]);
        assert!(m.warnings.iter().any(|w| w.contains("broken")));
        assert!(meta(r#"{"pack":{"description":"d","min_format":121,"max_format":121},"overlays":{"entries":[{"min_format":121,"max_format":121,"directory":"a/b"}]}}"#).is_err());
        // pre-minor overlays must declare "formats" when any overlay supports <= 81
        assert!(meta(r#"{"pack":{"description":"d","min_format":121,"max_format":121},"overlays":{"entries":[{"min_format":70,"max_format":121,"directory":"x"}]}}"#).is_err());
        let m = meta(r#"{"pack":{"description":"d","min_format":121,"max_format":121},"overlays":{"entries":[{"min_format":70,"max_format":121,"formats":[70,81],"directory":"x"}]}}"#).unwrap();
        assert_eq!(m.overlays, ["x/"]);
    }
}
