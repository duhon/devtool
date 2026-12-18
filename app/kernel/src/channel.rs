//! A `BroadcastChannel` the App windows tell each other on; it closes when dropped.

use crate::js::error;
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use web_sys::BroadcastChannel;

thread_local! {
    /// Tells this window's messages apart: a window does not hear itself through another channel object.
    static WINDOW: JsValue = JsValue::from_f64(js_sys::Math::random());
}

pub struct Channel {
    channel: BroadcastChannel,
    _heard: Closure<dyn FnMut(JsValue)>,
}

impl Channel {
    /// Listens on `name`: `heard` runs for every message another window posts.
    pub fn listen(name: &str, mut heard: impl FnMut() + 'static) -> Result<Self, String> {
        let channel = BroadcastChannel::new(name).map_err(error)?;
        let heard = Closure::<dyn FnMut(JsValue)>::new(move |event: JsValue| {
            let sender =
                js_sys::Reflect::get(&event, &JsValue::from_str("data")).unwrap_or_default();
            if !WINDOW.with(|window| *window == sender) {
                heard();
            }
        });
        channel.set_onmessage(Some(heard.as_ref().unchecked_ref()));
        Ok(Self {
            channel,
            _heard: heard,
        })
    }

    /// Tells the windows listening on this channel.
    pub fn post(&self) {
        if let Err(failure) = WINDOW.with(|window| self.channel.post_message(window)) {
            web_sys::console::error_1(&failure);
        }
    }

    /// Tells the windows listening on `name` once.
    pub fn announce(name: &str) {
        match BroadcastChannel::new(name) {
            Ok(channel) => {
                if let Err(failure) = WINDOW.with(|window| channel.post_message(window)) {
                    web_sys::console::error_1(&failure);
                }
                channel.close();
            }
            Err(failure) => web_sys::console::error_1(&failure),
        }
    }
}

impl Drop for Channel {
    fn drop(&mut self) {
        self.channel.set_onmessage(None);
        self.channel.close();
    }
}
