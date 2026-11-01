//! Typed `world_gen_settings.dat` (26.3 `WorldGenSettings`, `WorldOptions`, `WorldDimensions`,
//! `LevelStem`, chunk generators and biome sources) with NBT and JSON codecs.
//!
//! Registry references (dimension type, noise settings, biomes) are `Ref::Named` ids or
//! `Ref::Inline` compounds. Inline data is carried through NBT unchanged; it cannot be built
//! from JSON (that needs the full registry codecs) and is refused there with an explicit error.
use crate::seed::{SeedInput, random_seed};
use crate::{Error, Result, invalid};
use mc_nbt::{Compound, CompoundExt, List, Tag};
use serde_json::Value;

/// Max flat layer height sum: `DimensionType.Y_SIZE`.
pub const Y_SIZE: i32 = 4064;
pub const OVERWORLD: &str = "minecraft:overworld";
pub const THE_NETHER: &str = "minecraft:the_nether";
pub const THE_END: &str = "minecraft:the_end";

/// Normalize an identifier like `Identifier.tryParse` + `toString` (default namespace `minecraft`).
pub fn normalize_id(s: &str) -> Result<String> {
    let (ns, path) = match s.split_once(':') {
        Some((n, p)) => (if n.is_empty() { "minecraft" } else { n }, p),
        None => ("minecraft", s),
    };
    let ns_ok = !ns.is_empty() && ns.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.'));
    let path_ok = !path.is_empty()
        && path
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.' | b'/'));
    if ns_ok && path_ok {
        Ok(format!("{ns}:{path}"))
    } else {
        Err(invalid(format!("invalid identifier {s:?}")))
    }
}

/// A registry reference: by id, or an inline definition (`RegistryFileCodec`).
#[derive(Clone, Debug, PartialEq)]
pub enum Ref {
    Named(String),
    Inline(Compound),
}
impl Ref {
    pub fn named(id: &str) -> Ref {
        Ref::Named(id.to_string())
    }
    pub fn id(&self) -> Option<&str> {
        match self {
            Ref::Named(s) => Some(s),
            Ref::Inline(_) => None,
        }
    }
    fn to_tag(&self) -> Tag {
        match self {
            Ref::Named(s) => Tag::String(s.clone()),
            Ref::Inline(c) => Tag::Compound(c.clone()),
        }
    }
    fn from_tag(t: &Tag, what: &str) -> Result<Ref> {
        match t {
            Tag::String(s) => Ok(Ref::Named(normalize_id(s)?)),
            Tag::Compound(c) => Ok(Ref::Inline(c.clone())),
            _ => Err(invalid(format!("{what}: expected id or inline compound"))),
        }
    }
    fn from_json(v: &Value, what: &str) -> Result<Ref> {
        match v {
            Value::String(s) => Ok(Ref::Named(normalize_id(s)?)),
            _ => Err(Error::Unsupported(format!("{what}: inline registry definitions cannot be built from JSON"))),
        }
    }
}

/// `HolderSet` as encoded by the vanilla `HolderSetCodec` (compact: a single element is a bare id).
#[derive(Clone, Debug, PartialEq)]
pub enum HolderSet {
    /// Tag id without the leading `#`.
    Tag(String),
    Direct(Vec<String>),
}
impl HolderSet {
    fn to_tag(&self) -> Tag {
        match self {
            HolderSet::Tag(t) => Tag::String(format!("#{t}")),
            HolderSet::Direct(v) if v.len() == 1 => Tag::String(v[0].clone()),
            HolderSet::Direct(v) => Tag::List(if v.is_empty() { List::Empty } else { List::String(v.clone()) }),
        }
    }
    fn parse_one(s: &str) -> Result<HolderSet> {
        match s.strip_prefix('#') {
            Some(t) => Ok(HolderSet::Tag(normalize_id(t)?)),
            None => Ok(HolderSet::Direct(vec![normalize_id(s)?])),
        }
    }
    fn from_tag(t: &Tag) -> Result<HolderSet> {
        match t {
            Tag::String(s) => Self::parse_one(s),
            Tag::List(List::Empty) => Ok(HolderSet::Direct(vec![])),
            Tag::List(List::String(v)) => Ok(HolderSet::Direct(
                v.iter().map(|s| normalize_id(s)).collect::<Result<Vec<_>>>()?,
            )),
            _ => Err(Error::Unsupported("holder set with inline elements".into())),
        }
    }
    fn from_json(v: &Value) -> Result<HolderSet> {
        match v {
            Value::String(s) => Self::parse_one(s),
            Value::Array(a) => Ok(HolderSet::Direct(
                a.iter()
                    .map(|e| match e {
                        Value::String(s) => normalize_id(s),
                        _ => Err(Error::Unsupported("holder set with inline elements".into())),
                    })
                    .collect::<Result<Vec<_>>>()?,
            )),
            _ => Err(invalid("holder set must be a string or list")),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FlatLayer {
    pub block: String,
    pub height: i32,
}

/// vanilla: `FlatLevelGeneratorSettings.CODEC`.
#[derive(Clone, Debug, PartialEq)]
pub struct FlatSettings {
    pub structure_overrides: Option<HolderSet>,
    pub layers: Vec<FlatLayer>,
    pub lakes: bool,
    pub features: bool,
    pub biome: Ref,
}
impl FlatSettings {
    pub fn validate(&self) -> Result<()> {
        let mut total = 0i64;
        for l in &self.layers {
            if !(0..=Y_SIZE).contains(&l.height) {
                return Err(invalid(format!("flat layer height {} outside 0..={Y_SIZE}", l.height)));
            }
            if mc_data::registries::BLOCK.id_of(&l.block).is_none() {
                return Err(invalid(format!("unknown block {} in flat layers", l.block)));
            }
            total += i64::from(l.height);
        }
        if total > i64::from(Y_SIZE) {
            return Err(invalid(format!("Sum of layer heights is > {Y_SIZE}")));
        }
        Ok(())
    }
    pub fn to_nbt(&self) -> Compound {
        let mut c = Compound::new();
        if let Some(s) = &self.structure_overrides {
            c.insert("structure_overrides".into(), s.to_tag());
        }
        let layers = self
            .layers
            .iter()
            .map(|l| {
                let mut e = Compound::new();
                e.insert("height".into(), Tag::Int(l.height));
                e.insert("block".into(), Tag::String(l.block.clone()));
                e
            })
            .collect::<Vec<_>>();
        c.insert(
            "layers".into(),
            Tag::List(if layers.is_empty() { List::Empty } else { List::Compound(layers) }),
        );
        c.insert("lakes".into(), Tag::Byte(self.lakes as i8));
        c.insert("features".into(), Tag::Byte(self.features as i8));
        c.insert("biome".into(), self.biome.to_tag());
        c
    }
    pub fn from_nbt(c: &Compound) -> Result<Self> {
        let layers = match c.get("layers") {
            Some(Tag::List(List::Empty)) => vec![],
            Some(Tag::List(List::Compound(v))) => v
                .iter()
                .map(|e| {
                    Ok(FlatLayer {
                        block: normalize_id(e.get_str("block").ok_or_else(|| invalid("flat layer without block"))?)?,
                        height: e.get_i32("height").ok_or_else(|| invalid("flat layer without height"))?,
                    })
                })
                .collect::<Result<Vec<_>>>()?,
            _ => return Err(invalid("flat settings: missing layers")),
        };
        let out = FlatSettings {
            structure_overrides: c.get("structure_overrides").map(HolderSet::from_tag).transpose()?,
            layers,
            lakes: c.get_bool("lakes").unwrap_or(false),
            features: c.get_bool("features").unwrap_or(false),
            // vanilla logs "Unknown biome, defaulting to plains" when absent
            biome: match c.get("biome") {
                Some(t) => Ref::from_tag(t, "flat biome")?,
                None => Ref::named("minecraft:plains"),
            },
        };
        out.validate()?;
        Ok(out)
    }
    /// Parse the JSON of the `generator-settings` server property / a world preset.
    pub fn from_json(v: &Value) -> Result<Self> {
        let o = v.as_object().ok_or_else(|| invalid("flat settings must be a JSON object"))?;
        let layers = o
            .get("layers")
            .and_then(Value::as_array)
            .ok_or_else(|| invalid("No key layers in flat settings"))?
            .iter()
            .map(|e| {
                let height = e
                    .get("height")
                    .and_then(Value::as_i64)
                    .and_then(|h| i32::try_from(h).ok())
                    .ok_or_else(|| invalid("flat layer without integer height"))?;
                let block = e
                    .get("block")
                    .and_then(Value::as_str)
                    .ok_or_else(|| invalid("flat layer without block"))?;
                Ok(FlatLayer { block: normalize_id(block)?, height })
            })
            .collect::<Result<Vec<_>>>()?;
        let flag = |k: &str| -> Result<bool> {
            match o.get(k) {
                None => Ok(false),
                Some(Value::Bool(b)) => Ok(*b),
                Some(_) => Err(invalid(format!("flat settings {k} must be a boolean"))),
            }
        };
        let out = FlatSettings {
            structure_overrides: o.get("structure_overrides").map(HolderSet::from_json).transpose()?,
            layers,
            lakes: flag("lakes")?,
            features: flag("features")?,
            biome: match o.get("biome") {
                Some(b) => Ref::from_json(b, "flat biome")?,
                None => Ref::named("minecraft:plains"),
            },
        };
        out.validate()?;
        Ok(out)
    }
}

/// vanilla: `BiomeSource` implementations.
#[derive(Clone, Debug, PartialEq)]
pub enum BiomeSource {
    /// `{type: multi_noise, preset}`
    MultiNoisePreset(String),
    /// `{type: multi_noise, biomes: [...]}` (entries retained raw)
    MultiNoiseDirect(Tag),
    Fixed(Ref),
    Checkerboard { biomes: HolderSet, scale: i32 },
    TheEnd,
    /// Unknown biome source type, retained as is.
    Other(Compound),
}
impl BiomeSource {
    pub fn to_nbt(&self) -> Compound {
        let mut c = Compound::new();
        match self {
            BiomeSource::MultiNoisePreset(p) => {
                c.insert("preset".into(), Tag::String(p.clone()));
                c.insert("type".into(), "minecraft:multi_noise".into());
            }
            BiomeSource::MultiNoiseDirect(t) => {
                c.insert("biomes".into(), t.clone());
                c.insert("type".into(), "minecraft:multi_noise".into());
            }
            BiomeSource::Fixed(b) => {
                c.insert("biome".into(), b.to_tag());
                c.insert("type".into(), "minecraft:fixed".into());
            }
            BiomeSource::Checkerboard { biomes, scale } => {
                c.insert("biomes".into(), biomes.to_tag());
                if *scale != 2 {
                    c.insert("scale".into(), Tag::Int(*scale));
                }
                c.insert("type".into(), "minecraft:checkerboard".into());
            }
            BiomeSource::TheEnd => {
                c.insert("type".into(), "minecraft:the_end".into());
            }
            BiomeSource::Other(o) => return o.clone(),
        }
        c
    }
    pub fn from_nbt(c: &Compound) -> Result<Self> {
        let ty = normalize_id(c.get_str("type").ok_or_else(|| invalid("biome source without type"))?)?;
        Ok(match ty.as_str() {
            "minecraft:multi_noise" => match (c.get("preset"), c.get("biomes")) {
                (Some(Tag::String(p)), _) => BiomeSource::MultiNoisePreset(normalize_id(p)?),
                (_, Some(b)) => BiomeSource::MultiNoiseDirect(b.clone()),
                _ => return Err(invalid("multi_noise biome source needs preset or biomes")),
            },
            "minecraft:fixed" => BiomeSource::Fixed(Ref::from_tag(
                c.get("biome").ok_or_else(|| invalid("fixed biome source without biome"))?,
                "fixed biome",
            )?),
            "minecraft:checkerboard" => {
                let scale = c.get_i32("scale").unwrap_or(2);
                if !(0..=62).contains(&scale) {
                    return Err(invalid("checkerboard scale outside 0..=62"));
                }
                BiomeSource::Checkerboard {
                    biomes: HolderSet::from_tag(c.get("biomes").ok_or_else(|| invalid("checkerboard without biomes"))?)?,
                    scale,
                }
            }
            "minecraft:the_end" => BiomeSource::TheEnd,
            _ => BiomeSource::Other(c.clone()),
        })
    }
    pub fn from_json(v: &Value) -> Result<Self> {
        let o = v.as_object().ok_or_else(|| invalid("biome_source must be an object"))?;
        let ty = normalize_id(o.get("type").and_then(Value::as_str).ok_or_else(|| invalid("biome source without type"))?)?;
        Ok(match ty.as_str() {
            "minecraft:multi_noise" => match o.get("preset").and_then(Value::as_str) {
                Some(p) => BiomeSource::MultiNoisePreset(normalize_id(p)?),
                None => {
                    return Err(Error::Unsupported(
                        "multi_noise biome source with explicit biome parameters from JSON".into(),
                    ));
                }
            },
            "minecraft:fixed" => BiomeSource::Fixed(Ref::from_json(
                o.get("biome").ok_or_else(|| invalid("fixed biome source without biome"))?,
                "fixed biome",
            )?),
            "minecraft:checkerboard" => {
                let scale = match o.get("scale") {
                    None => 2,
                    Some(s) => s
                        .as_i64()
                        .filter(|s| (0..=62).contains(s))
                        .ok_or_else(|| invalid("checkerboard scale outside 0..=62"))? as i32,
                };
                BiomeSource::Checkerboard {
                    biomes: HolderSet::from_json(o.get("biomes").ok_or_else(|| invalid("checkerboard without biomes"))?)?,
                    scale,
                }
            }
            "minecraft:the_end" => BiomeSource::TheEnd,
            other => return Err(Error::Unsupported(format!("biome source type {other} from JSON"))),
        })
    }
}

/// vanilla: `ChunkGenerator` implementations.
#[derive(Clone, Debug, PartialEq)]
pub enum Generator {
    Noise { biome_source: BiomeSource, settings: Ref },
    Flat(FlatSettings),
    Debug,
    /// Unknown generator type, retained as is.
    Other(Compound),
}
impl Generator {
    pub fn type_id(&self) -> &str {
        match self {
            Generator::Noise { .. } => "minecraft:noise",
            Generator::Flat(_) => "minecraft:flat",
            Generator::Debug => "minecraft:debug",
            Generator::Other(c) => c.get_str("type").unwrap_or("?"),
        }
    }
    pub fn to_nbt(&self) -> Compound {
        let mut c = Compound::new();
        match self {
            Generator::Noise { biome_source, settings } => {
                c.insert("settings".into(), settings.to_tag());
                c.insert("biome_source".into(), Tag::Compound(biome_source.to_nbt()));
            }
            Generator::Flat(f) => {
                c.insert("settings".into(), Tag::Compound(f.to_nbt()));
            }
            Generator::Debug => {}
            Generator::Other(o) => return o.clone(),
        }
        c.insert("type".into(), self.type_id().into());
        c
    }
    pub fn from_nbt(c: &Compound) -> Result<Self> {
        let ty = normalize_id(c.get_str("type").ok_or_else(|| invalid("generator without type"))?)?;
        Ok(match ty.as_str() {
            "minecraft:noise" => Generator::Noise {
                biome_source: BiomeSource::from_nbt(
                    c.get_compound("biome_source").ok_or_else(|| invalid("noise generator without biome_source"))?,
                )?,
                settings: Ref::from_tag(
                    c.get("settings").ok_or_else(|| invalid("noise generator without settings"))?,
                    "noise settings",
                )?,
            },
            "minecraft:flat" => Generator::Flat(FlatSettings::from_nbt(
                c.get_compound("settings").ok_or_else(|| invalid("flat generator without settings"))?,
            )?),
            "minecraft:debug" => Generator::Debug,
            _ => Generator::Other(c.clone()),
        })
    }
    pub fn from_json(v: &Value) -> Result<Self> {
        let o = v.as_object().ok_or_else(|| invalid("generator must be an object"))?;
        let ty = normalize_id(o.get("type").and_then(Value::as_str).ok_or_else(|| invalid("generator without type"))?)?;
        Ok(match ty.as_str() {
            "minecraft:noise" => Generator::Noise {
                biome_source: BiomeSource::from_json(o.get("biome_source").ok_or_else(|| invalid("noise generator without biome_source"))?)?,
                settings: Ref::from_json(o.get("settings").ok_or_else(|| invalid("noise generator without settings"))?, "noise settings")?,
            },
            "minecraft:flat" => Generator::Flat(FlatSettings::from_json(
                o.get("settings").ok_or_else(|| invalid("flat generator without settings"))?,
            )?),
            "minecraft:debug" => Generator::Debug,
            other => return Err(Error::Unsupported(format!("chunk generator type {other} from JSON"))),
        })
    }
}

/// vanilla: `LevelStem` (dimension type + generator).
#[derive(Clone, Debug, PartialEq)]
pub struct LevelStem {
    pub dimension_type: Ref,
    pub generator: Generator,
}
impl LevelStem {
    pub fn to_nbt(&self) -> Compound {
        let mut c = Compound::new();
        c.insert("generator".into(), Tag::Compound(self.generator.to_nbt()));
        c.insert("type".into(), self.dimension_type.to_tag());
        c
    }
    pub fn from_nbt(c: &Compound) -> Result<Self> {
        Ok(Self {
            dimension_type: Ref::from_tag(c.get("type").ok_or_else(|| invalid("dimension without type"))?, "dimension type")?,
            generator: Generator::from_nbt(c.get_compound("generator").ok_or_else(|| invalid("dimension without generator"))?)?,
        })
    }
    pub fn from_json(v: &Value) -> Result<Self> {
        let o = v.as_object().ok_or_else(|| invalid("dimension must be an object"))?;
        Ok(Self {
            dimension_type: Ref::from_json(o.get("type").ok_or_else(|| invalid("dimension without type"))?, "dimension type")?,
            generator: Generator::from_json(o.get("generator").ok_or_else(|| invalid("dimension without generator"))?)?,
        })
    }
}

/// vanilla: `WorldDimensions`. Order of the Vec is the file order; saving uses
/// `WorldDimensions.keysInOrder` (overworld, nether, end, then the rest). Equality ignores order
/// (it is a map).
#[derive(Clone, Debug)]
pub struct WorldDimensions {
    pub dimensions: Vec<(String, LevelStem)>,
}
impl PartialEq for WorldDimensions {
    fn eq(&self, other: &Self) -> bool {
        self.dimensions.len() == other.dimensions.len()
            && self.dimensions.iter().all(|(k, v)| other.get(k) == Some(v))
    }
}
impl WorldDimensions {
    pub fn new(dimensions: Vec<(String, LevelStem)>) -> Result<Self> {
        let d = Self { dimensions };
        d.get(OVERWORLD).ok_or_else(|| invalid("Overworld settings missing"))?;
        Ok(d)
    }
    pub fn get(&self, id: &str) -> Option<&LevelStem> {
        self.dimensions.iter().find(|(k, _)| k == id).map(|(_, v)| v)
    }
    /// The overworld stem (always present for values built by [`WorldDimensions::new`]).
    pub fn overworld(&self) -> Option<&LevelStem> {
        self.get(OVERWORLD)
    }
    pub fn set_overworld_generator(&mut self, generator: Generator) {
        if let Some((_, s)) = self.dimensions.iter_mut().find(|(k, _)| k == OVERWORLD) {
            s.generator = generator;
        }
    }
    pub fn is_debug(&self) -> bool {
        self.overworld().is_some_and(|s| matches!(s.generator, Generator::Debug))
    }
    pub fn is_flat(&self) -> bool {
        self.overworld().is_some_and(|s| matches!(s.generator, Generator::Flat(_)))
    }
    fn ordered(&self) -> Vec<&(String, LevelStem)> {
        let builtin = [OVERWORLD, THE_NETHER, THE_END];
        let mut out: Vec<_> = builtin.iter().filter_map(|b| self.dimensions.iter().find(|(k, _)| k == b)).collect();
        out.extend(self.dimensions.iter().filter(|(k, _)| !builtin.contains(&k.as_str())));
        out
    }
    pub fn to_nbt(&self) -> Compound {
        self.ordered().into_iter().map(|(k, v)| (k.clone(), Tag::Compound(v.to_nbt()))).collect()
    }
    pub fn from_nbt(c: &Compound) -> Result<Self> {
        let mut dims = Vec::new();
        for (k, v) in c {
            let stem = v.as_compound().ok_or_else(|| invalid(format!("dimension {k} is not a compound")))?;
            dims.push((normalize_id(k)?, LevelStem::from_nbt(stem)?));
        }
        Self::new(dims)
    }
    /// Parse a world preset JSON (`worldgen/world_preset/*.json`).
    pub fn from_preset_json(v: &Value) -> Result<Self> {
        let dims = v
            .get("dimensions")
            .and_then(Value::as_object)
            .ok_or_else(|| invalid("world preset without dimensions"))?;
        let mut out = Vec::new();
        for (k, stem) in dims {
            out.push((normalize_id(k)?, LevelStem::from_json(stem)?));
        }
        Self::new(out)
    }
}

/// vanilla: `WorldOptions`.
#[derive(Clone, Debug, PartialEq)]
pub struct WorldOptions {
    pub seed: i64,
    pub generate_structures: bool,
    pub bonus_chest: bool,
    pub legacy_custom_options: Option<String>,
}
impl WorldOptions {
    pub fn new(seed: &SeedInput, generate_structures: bool, bonus_chest: bool) -> Self {
        Self { seed: seed.resolve(), generate_structures, bonus_chest, legacy_custom_options: None }
    }
    pub fn default_with_random_seed() -> Self {
        Self { seed: random_seed(), generate_structures: true, bonus_chest: false, legacy_custom_options: None }
    }
}

/// vanilla: `WorldGenSettings` saved data.
#[derive(Clone, Debug, PartialEq)]
pub struct WorldGenSettings {
    pub options: WorldOptions,
    pub dimensions: WorldDimensions,
}
impl WorldGenSettings {
    /// The `data` compound (`WorldGenSettings.CODEC`).
    pub fn to_nbt(&self) -> Compound {
        let mut c = Compound::new();
        c.insert("bonus_chest".into(), Tag::Byte(self.options.bonus_chest as i8));
        c.insert("seed".into(), Tag::Long(self.options.seed));
        c.insert("generate_structures".into(), Tag::Byte(self.options.generate_structures as i8));
        if let Some(l) = &self.options.legacy_custom_options {
            c.insert("legacy_custom_options".into(), Tag::String(l.clone()));
        }
        c.insert("dimensions".into(), Tag::Compound(self.dimensions.to_nbt()));
        c
    }
    pub fn from_nbt(data: &Compound) -> Result<Self> {
        let seed = data.get("seed").and_then(Tag::as_i64).ok_or_else(|| invalid("world_gen_settings: missing seed"))?;
        Ok(Self {
            options: WorldOptions {
                seed,
                generate_structures: data.get_bool("generate_structures").unwrap_or(true),
                bonus_chest: data.get_bool("bonus_chest").unwrap_or(false),
                legacy_custom_options: data.get_str("legacy_custom_options").map(str::to_owned),
            },
            dimensions: WorldDimensions::from_nbt(
                data.get_compound("dimensions").ok_or_else(|| invalid("world_gen_settings: missing dimensions"))?,
            )?,
        })
    }
}
