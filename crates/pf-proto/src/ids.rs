use serde::{Deserialize, Serialize};
use ts_rs::TS;

macro_rules! id {
    ($(#[$m:meta])* $name:ident($inner:ty), $ts:literal) => {
        $(#[$m])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, TS)]
        #[ts(export, type = $ts)]
        pub struct $name(pub $inner);
    };
}

id!(
    /// A member id: a positive integer, never reused in a room.
    MemberId(u32),
    "number"
);
id!(
    /// A stored chat message's id, assigned by its server.
    MsgId(u32),
    "number"
);
id!(
    /// A jam song's id (a uuid, or `[\w-]{1,64}`).
    SongId(String),
    "string"
);
id!(
    /// A track's id inside its song (the song's `next` counter).
    TrackId(u32),
    "number"
);
id!(
    /// A clip's id inside its song (shares the song's `next` counter).
    ClipId(u32),
    "number"
);
id!(
    /// Milliseconds since the epoch (a room time), a whole number.
    Ms(u64),
    "number"
);
