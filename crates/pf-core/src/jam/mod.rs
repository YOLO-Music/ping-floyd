//! The jam room's core (jam-next.md, PR A, #958): today's rules ported (`rules`, `pass`, `edit`), the room's songs
//! and edits as the Store holds them (`state`), takes that never get lost (`take`), the file cache (`files`), what
//! changed since you were here (`news`), and the view model (`vm`). The song format is today's JSON, both ways.

pub mod edit;
mod js;
pub mod pass;
pub mod rules;
