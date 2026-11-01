//! Player data (`players/data/<uuid>.dat`). vanilla: `PlayerDataStorage`,
//! `LevelResource.PLAYER_DATA_DIR = "players/data"`.
//!
//! Vanilla 26.3 never reads the pre-26.x `playerdata/` folder at runtime: `PlayerStorageFileFix`
//! moves it to `players/data` while upgrading an old world. mcrs does not run file fixers, so a
//! legacy file is reported as [`PlayerLoad::LegacyLayout`] instead of "new player" and nothing is
//! ever written to `playerdata/`.
use crate::{Error, Result, Versioned, check_version, data_version, files::file_name_date, invalid, read_gzip_nbt, write_gzip_nbt};
use mc_nbt::{Compound, List, Tag};
use std::path::{Path, PathBuf};

/// vanilla: `LevelResource.PLAYER_DATA_DIR`.
pub const PLAYER_DATA_DIR: &str = "players/data";
/// vanilla: `PlayerStorageFileFix` source folder (pre-26.x worlds).
pub const LEGACY_PLAYER_DATA_DIR: &str = "playerdata";

#[derive(Clone, Debug)]
pub struct PlayerData {
    pub raw: Compound,
}

fn check_uuid(uuid: &str) -> Result<()> {
    if uuid.len() != 36
        || !uuid.bytes().enumerate().all(|(i, b)| if [8, 13, 18, 23].contains(&i) { b == b'-' } else { b.is_ascii_hexdigit() })
    {
        return Err(invalid("invalid player UUID"));
    }
    Ok(())
}
/// `world/players/data/<uuid>.dat`.
pub fn player_data_path(world: &Path, uuid: &str) -> Result<PathBuf> {
    check_uuid(uuid)?;
    Ok(world.join(PLAYER_DATA_DIR).join(format!("{uuid}.dat")))
}

/// Which file a player was loaded from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayerSource {
    /// `<uuid>.dat`
    Primary,
    /// `<uuid>.dat_old` (the primary file was missing or unreadable)
    Backup,
}

/// Result of [`PlayerData::load`].
#[derive(Clone, Debug)]
pub enum PlayerLoad {
    /// No file in `players/data` and no legacy file: a new player.
    Absent,
    /// Read successfully. Non-5023 data is returned raw in `Versioned::{NeedsUpgrade, Newer}`.
    Found {
        data: Versioned<PlayerData>,
        source: PlayerSource,
        /// `<uuid>_corrupted_<date>.dat` copy of an unreadable primary file (vanilla `backup`).
        corrupted_copy: Option<PathBuf>,
    },
    /// Only `playerdata/<uuid>.dat` exists: the world needs vanilla's file fixer
    /// (`PlayerStorageFileFix`). Do not treat this player as new.
    LegacyLayout { path: PathBuf },
}

impl PlayerData {
    /// vanilla: `PlayerDataStorage.load`: `<uuid>.dat`, else (after copying an unreadable file
    /// to `<uuid>_corrupted_<date>.dat`) `<uuid>.dat_old`. When both exist but neither can be
    /// read this is an error, never [`PlayerLoad::Absent`].
    pub fn load(world: &Path, uuid: &str) -> Result<PlayerLoad> {
        let primary = player_data_path(world, uuid)?;
        let dir = world.join(PLAYER_DATA_DIR);
        let old = dir.join(format!("{uuid}.dat_old"));
        let try_read = |p: &Path| -> Option<Result<Compound>> { p.is_file().then(|| read_gzip_nbt(p)) };
        let wrap = |raw: Compound| Versioned::classify(raw, |raw| Ok(PlayerData { raw }));
        let mut corrupted_copy = None;
        let mut primary_error = None;
        match try_read(&primary) {
            Some(Ok(raw)) => return Ok(PlayerLoad::Found { data: wrap(raw)?, source: PlayerSource::Primary, corrupted_copy }),
            Some(Err(e)) => {
                let c = dir.join(format!("{uuid}_corrupted_{}.dat", file_name_date()));
                if std::fs::copy(&primary, &c).is_ok() {
                    corrupted_copy = Some(c);
                }
                primary_error = Some(e);
            }
            None => {}
        }
        match try_read(&old) {
            Some(Ok(raw)) => Ok(PlayerLoad::Found { data: wrap(raw)?, source: PlayerSource::Backup, corrupted_copy }),
            Some(Err(e)) => Err(match primary_error {
                Some(p) => invalid(format!("{}: {p}; {}: {e}", primary.display(), old.display())),
                None => e,
            }),
            None => match primary_error {
                Some(e) => Err(e),
                None => {
                    let legacy = world.join(LEGACY_PLAYER_DATA_DIR).join(format!("{uuid}.dat"));
                    if legacy.is_file() { Ok(PlayerLoad::LegacyLayout { path: legacy }) } else { Ok(PlayerLoad::Absent) }
                }
            },
        }
    }
    /// Strict variant of [`PlayerData::load`]: a 5023 record or an error (`NotFound` I/O error
    /// for a new player, `Error::Version`, `Error::LegacyLayout`).
    pub fn read(world: &Path, uuid: &str) -> Result<Self> {
        match Self::load(world, uuid)? {
            PlayerLoad::Found { data, .. } => data.into_result(),
            PlayerLoad::Absent => {
                Err(std::io::Error::new(std::io::ErrorKind::NotFound, format!("no player data for {uuid} in {PLAYER_DATA_DIR}")).into())
            }
            PlayerLoad::LegacyLayout { path } => Err(Error::LegacyLayout(format!(
                "{} exists but 26.3 reads {PLAYER_DATA_DIR}/ (vanilla PlayerStorageFileFix)",
                path.display()
            ))),
        }
    }
    /// vanilla: `PlayerDataStorage.save` (`<uuid>.dat`, previous file kept as `<uuid>.dat_old`).
    /// Refuses (`Error::Protected`) to replace a readable file of another DataVersion: an
    /// un-upgraded player must not be overwritten by a fresh one. See [`PlayerData::write_replacing`].
    pub fn write(&self, world: &Path, uuid: &str, sync: bool) -> Result<()> {
        check_version(&self.raw)?;
        let path = player_data_path(world, uuid)?;
        if path.is_file()
            && let Ok(existing) = read_gzip_nbt(&path)
            && data_version(&existing) != Some(crate::DATA_VERSION)
        {
            return Err(Error::Protected(format!(
                "{} has DataVersion {:?}; upgrade it first or use write_replacing",
                path.display(),
                data_version(&existing)
            )));
        }
        write_gzip_nbt(path, &self.raw, sync, true)
    }
    /// [`PlayerData::write`] without the DataVersion guard (after an explicit upgrade).
    pub fn write_replacing(&self, world: &Path, uuid: &str, sync: bool) -> Result<()> {
        check_version(&self.raw)?;
        write_gzip_nbt(player_data_path(world, uuid)?, &self.raw, sync, true)
    }
    pub fn position(&self) -> Option<[f64; 3]> {
        match self.raw.get("Pos")? {
            Tag::List(List::Double(v)) if v.len() == 3 => Some([v[0], v[1], v[2]]),
            _ => None,
        }
    }
    pub fn dimension(&self) -> Option<&str> {
        match self.raw.get("Dimension")? {
            Tag::String(s) => Some(s),
            _ => None,
        }
    }
    pub fn game_mode(&self) -> Option<i32> {
        match self.raw.get("playerGameType")? {
            Tag::Int(v) => Some(*v),
            _ => None,
        }
    }
    pub fn inventory(&self) -> Option<&[Compound]> {
        match self.raw.get("Inventory")? {
            Tag::List(List::Compound(v)) => Some(v),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const UUID: &str = "f3cb0527-6887-3812-8a10-13ebfbcccad0";
    fn tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("mcrs-player-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }
    fn player(v: i32, x: f64) -> PlayerData {
        let mut raw = Compound::new();
        raw.insert("DataVersion".into(), Tag::Int(v));
        raw.insert("Pos".into(), Tag::List(List::Double(vec![x, 64.0, 0.0])));
        PlayerData { raw }
    }
    /// Review C1: 26.3 keeps players in players/data, never playerdata/.
    #[test]
    fn players_data_dir_and_backup() {
        let w = tmp("dir");
        player(crate::DATA_VERSION, 1.0).write(&w, UUID, true).unwrap();
        assert!(w.join("players/data").join(format!("{UUID}.dat")).is_file());
        assert!(!w.join("playerdata").exists(), "never written to the legacy folder");
        player(crate::DATA_VERSION, 2.0).write(&w, UUID, true).unwrap();
        assert_eq!(PlayerData::read(&w, UUID).unwrap().position(), Some([2.0, 64.0, 0.0]));
        // corrupt primary: copied aside, .dat_old used
        std::fs::write(w.join("players/data").join(format!("{UUID}.dat")), b"junk").unwrap();
        match PlayerData::load(&w, UUID).unwrap() {
            PlayerLoad::Found { data: Versioned::Current(p), source: PlayerSource::Backup, corrupted_copy: Some(c) } => {
                assert_eq!(p.position(), Some([1.0, 64.0, 0.0]));
                assert_eq!(std::fs::read(c).unwrap(), b"junk");
            }
            other => panic!("{other:?}"),
        }
        std::fs::write(w.join("players/data").join(format!("{UUID}.dat_old")), b"junk").unwrap();
        assert!(PlayerData::load(&w, UUID).is_err(), "unreadable files are not a new player");
        std::fs::remove_dir_all(w).unwrap();
    }
    #[test]
    fn legacy_layout_and_versions_are_not_new_players() {
        let w = tmp("legacy");
        assert!(matches!(PlayerData::load(&w, UUID).unwrap(), PlayerLoad::Absent));
        let legacy = w.join("playerdata");
        std::fs::create_dir_all(&legacy).unwrap();
        write_gzip_nbt(legacy.join(format!("{UUID}.dat")), &player(4000, 0.0).raw, false, false).unwrap();
        assert!(matches!(PlayerData::load(&w, UUID).unwrap(), PlayerLoad::LegacyLayout { .. }));
        assert!(matches!(PlayerData::read(&w, UUID), Err(Error::LegacyLayout(_))));
        // an older record is returned raw, and a fresh player cannot overwrite it
        write_gzip_nbt(player_data_path(&w, UUID).unwrap(), &player(4000, 5.0).raw, false, false).unwrap();
        match PlayerData::load(&w, UUID).unwrap() {
            PlayerLoad::Found { data: Versioned::NeedsUpgrade { data_version: Some(4000), raw }, .. } => {
                assert_eq!(raw, player(4000, 5.0).raw)
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(PlayerData::read(&w, UUID), Err(Error::Version(4000))));
        assert!(matches!(player(crate::DATA_VERSION, 0.0).write(&w, UUID, false), Err(Error::Protected(_))));
        player(crate::DATA_VERSION, 0.0).write_replacing(&w, UUID, false).unwrap();
        assert!(PlayerData::read(&w, UUID).is_ok());
        std::fs::remove_dir_all(w).unwrap();
    }
}
