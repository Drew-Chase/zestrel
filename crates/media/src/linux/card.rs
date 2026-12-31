//! Which graphics card draws the desktop.

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::{Connection, Dispatch, QueueHandle, delegate_noop};
use wayland_protocols::wp::linux_dmabuf::zv1::client::zwp_linux_dmabuf_feedback_v1::{self, ZwpLinuxDmabufFeedbackV1};
use wayland_protocols::wp::linux_dmabuf::zv1::client::zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1;

use crate::vulkan::Card;

#[derive(Default)]
struct Answer(Option<Card>);

/// `None` if the desktop doesn't say.
pub fn of_desktop() -> Option<Card> {
    let connection = Connection::connect_to_env().ok()?;
    let (globals, mut queue) = registry_queue_init::<Answer>(&connection).ok()?;
    let handle = queue.handle();
    let dmabuf: ZwpLinuxDmabufV1 = globals.bind(&handle, 4..=5, ()).ok()?;
    dmabuf.get_default_feedback(&handle, ());
    let mut answer = Answer::default();
    queue.roundtrip(&mut answer).ok()?;
    answer.0
}

/// From the number that Wayland sends as bytes.
pub fn from_bytes(device: Vec<u8>) -> Option<Card> {
    let number = u64::from_ne_bytes(device.try_into().ok()?);
    Some(Card::File(
        rustix::fs::major(number).into(),
        rustix::fs::minor(number).into(),
    ))
}

impl Dispatch<WlRegistry, GlobalListContents> for Answer {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwpLinuxDmabufFeedbackV1, ()> for Answer {
    fn event(
        answer: &mut Self,
        _: &ZwpLinuxDmabufFeedbackV1,
        event: zwp_linux_dmabuf_feedback_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwp_linux_dmabuf_feedback_v1::Event::MainDevice { device } = event {
            answer.0 = from_bytes(device);
        }
    }
}

delegate_noop!(Answer: ignore ZwpLinuxDmabufV1);
