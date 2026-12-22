//! Room stickers (#623): the welcome names them; a picture is asked for when a screen first shows it.
use pf_proto::{ClientMsg, StickerReq};

use super::{Clock, Identity, ReadStore, Socket, Store};
use crate::StickerVm;

impl<S: Socket, C: Clock, I: Identity, R: ReadStore> Store<S, C, I, R> {
    /// The welcome's names (`None`: the server has no stickers); pictures are asked for afresh.
    pub(super) fn set_stickers(&mut self, names: Option<Vec<String>>) {
        self.stickers_asked.clear();
        self.chat.stickers = names.map(|n| n.into_iter().map(|name| StickerVm { name, pic: None }).collect());
    }

    /// An admin's change: the pictures we have stay, a removed one's goes.
    pub(super) fn change_stickers(&mut self, names: Vec<String>) {
        let had = self.chat.stickers.take().unwrap_or_default();
        self.stickers_asked.retain(|n| names.contains(n));
        self.chat.stickers = Some(
            names
                .into_iter()
                .map(|name| {
                    let pic = had.iter().find(|s| s.name == name).and_then(|s| s.pic.clone());
                    StickerVm { name, pic }
                })
                .collect(),
        );
    }

    pub(super) fn sticker_pic(&mut self, name: &str, pic: &str) {
        // a picture from other people: only an image data: URL, never a link we'd fetch
        let image = ["png", "gif", "webp"]
            .iter()
            .any(|k| pic.starts_with(&format!("data:image/{k};base64,")));
        if let Some(s) = self
            .chat
            .stickers
            .iter_mut()
            .flatten()
            .find(|s| image && s.name == name)
        {
            s.pic = Some(pic.into());
        }
    }

    pub(super) fn sticker(&mut self, req: StickerReq) {
        let StickerReq::Get { name } = &req else {
            return self.change(&ClientMsg::Sticker(req)); // admins only: the room says so
        };
        let wanted = self
            .chat
            .stickers
            .iter()
            .flatten()
            .any(|s| s.name == *name && s.pic.is_none());
        if wanted && self.is_joined() && self.stickers_asked.insert(name.clone()) {
            self.send(&ClientMsg::Sticker(req));
        }
    }
}
