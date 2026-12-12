use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::error::ParseEnumError;

macro_rules! define_str_enum {
    (
        $name:ident, $kind:literal {
            $( $variant:ident => $str_val:literal ),+ $(,)?
        }
    ) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, ToSchema)]
        #[serde(rename_all = "snake_case")]
        pub enum $name {
            $(
                #[serde(rename = $str_val)]
                $variant,
            )+
        }

        impl $name {
            pub const fn as_str(self) -> &'static str {
                match self {
                    $( Self::$variant => $str_val, )+
                }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl FromStr for $name {
            type Err = ParseEnumError;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                let trimmed = s.trim();
                $(
                    if trimmed.eq_ignore_ascii_case($str_val) {
                        return Ok(Self::$variant);
                    }
                )+
                Err(ParseEnumError::new($kind, s))
            }
        }
    };
}

define_str_enum!(MediaType, "media_type" {
    Movie => "movie",
    Series => "series",
    Anime => "anime",
});

define_str_enum!(VirtualMediaType, "virtual_media_type" {
    Any => "any",
    Movie => "movie",
    Series => "series",
    Anime => "anime",
});

define_str_enum!(SeriesType, "series_type" {
    Standard => "standard",
    Daily => "daily",
    Anime => "anime",
});

define_str_enum!(EpisodeOrdering, "episode_ordering" {
    TmdbAired => "tmdb_aired",
    TmdbEpisodeGroup => "tmdb_episode_group",
    Absolute => "absolute",
    TvdbAired => "tvdb_aired",
});

define_str_enum!(MinimumAvailability, "minimum_availability" {
    Announced => "announced",
    InCinemas => "in_cinemas",
    Released => "released",
});

define_str_enum!(MonitorPreset, "monitor_preset" {
    All => "all",
    Future => "future",
    Missing => "missing",
    Existing => "existing",
    FirstSeason => "first_season",
    LatestSeason => "latest_season",
    Pilot => "pilot",
    None => "none",
});

define_str_enum!(ScanProfileMode, "scan_quality_profile_mode" {
    None => "none",
    LibraryDefault => "library_default",
    Explicit => "explicit",
    BestMatch => "best_match",
});

define_str_enum!(SourceKind, "source_kind" {
    Manual => "manual",
    Scan => "scan",
    Collection => "collection",
    ArrApi => "arr_api",
});

define_str_enum!(ExternalIdProvider, "external_id_provider" {
    TmdbMovie => "tmdb_movie",
    TmdbTv => "tmdb_tv",
    Tvdb => "tvdb",
    Imdb => "imdb",
    Tvmaze => "tvmaze",
    Anilist => "anilist",
    Anidb => "anidb",
    Mal => "mal",
});

define_str_enum!(ProfileMode, "profile_mode" {
    Simple => "simple",
    Advanced => "advanced",
});

define_str_enum!(DownloadProtocol, "download_protocol" {
    Torrent => "torrent",
    Usenet => "usenet",
});

define_str_enum!(IndexerProtocol, "indexer_protocol" {
    Newznab => "newznab",
    Torznab => "torznab",
    TorrentRss => "torrent_rss",
});

define_str_enum!(DownloadClientType, "download_client_type" {
    Qbittorrent => "qbittorrent",
    Transmission => "transmission",
    Deluge => "deluge",
    Rtorrent => "rtorrent",
    Sabnzbd => "sabnzbd",
    Nzbget => "nzbget",
    TorrentBlackhole => "torrent_blackhole",
    UsenetBlackhole => "usenet_blackhole",
});

define_str_enum!(FreeleechMode, "freeleech_mode" {
    None => "none",
    Prefer => "prefer",
    Only => "only",
});

define_str_enum!(DelayedGrabState, "delayed_grab_state" {
    Pending => "pending",
    Grabbed => "grabbed",
    Superseded => "superseded",
    Cancelled => "cancelled",
});

define_str_enum!(ActivityEventType, "activity_event_type" {
    Grabbed => "grabbed",
    Imported => "imported",
    Upgraded => "upgraded",
    Failed => "failed",
    Blocklisted => "blocklisted",
    ImportFailed => "import_failed",
    Relocated => "relocated",
    Deleted => "deleted",
});

define_str_enum!(MediaServerType, "media_server_type" {
    Plex => "plex",
    Jellyfin => "jellyfin",
    Emby => "emby",
});

define_str_enum!(NotificationChannelType, "notification_channel_type" {
    Discord => "discord",
    Ntfy => "ntfy",
    Gotify => "gotify",
    Pushover => "pushover",
    Telegram => "telegram",
    Webhook => "webhook",
});

define_str_enum!(PermissionEffect, "permission_effect" {
    Grant => "grant",
    Deny => "deny",
});

define_str_enum!(QueueClass, "queue_class" {
    DiskIo => "disk_io",
    ExternalApi => "external_api",
    Fast => "fast",
});

define_str_enum!(JobState, "job_state" {
    Queued => "queued",
    Running => "running",
    Succeeded => "succeeded",
    Failed => "failed",
    Cancelled => "cancelled",
});

define_str_enum!(OutboxState, "outbox_state" {
    Pending => "pending",
    Processing => "processing",
    Sent => "sent",
    Dead => "dead",
});

define_str_enum!(RoutingMode, "routing_mode" {
    Auto => "auto",
    Pinned => "pinned",
});

define_str_enum!(ImportConflictPolicy, "import_conflict_policy" {
    WarnKeepCurrent => "warn_keep_current",
    KeepBothDisambiguate => "keep_both_disambiguate",
    ReplaceExisting => "replace_existing",
});

define_str_enum!(RoutingStage, "routing_stage" {
    Add => "add",
    Import => "import",
    Retag => "retag",
    Reconcile => "reconcile",
});

define_str_enum!(HdrMatchMode, "hdr_match_mode" {
    Any => "any",
    HdrOnly => "hdr_only",
    SdrOnly => "sdr_only",
});

#[allow(clippy::derivable_impls)]
impl Default for HdrMatchMode {
    fn default() -> Self {
        Self::Any
    }
}

define_str_enum!(VersionFolderLayout, "version_folder_layout" {
    SharedFolder => "shared_folder",
    SeparateFolders => "separate_folders",
});

define_str_enum!(CollisionLevel, "collision_level" {
    None => "none",
    LibrarySibling => "library_sibling",
    PathOrLabelCollision => "path_or_label_collision",
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enum_roundtrip_and_case_insensitive_parse() {
        assert_eq!(MediaType::from_str("ANIME").unwrap(), MediaType::Anime);
        assert_eq!(MediaType::Anime.as_str(), "anime");
        assert!(MediaType::from_str("bogus").is_err());

        let s = serde_json::to_string(&QueueClass::ExternalApi).unwrap();
        assert_eq!(s, "\"external_api\"");
        let parsed: QueueClass = serde_json::from_str(&s).unwrap();
        assert_eq!(parsed, QueueClass::ExternalApi);
    }
}
