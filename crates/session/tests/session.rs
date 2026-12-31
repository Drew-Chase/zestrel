//! Two computers meet, on this one. The screen is made up, so this runs everywhere.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::time::timeout;
use uuid::Uuid;
use zestrel_net::{Cursor, Frame, FrameHeader, Input, Network, Numbers, SecretKey, ToViewer, send_frame};
use zestrel_protocol::{Control, RelayPass, Route, Visitor};
use zestrel_session::{Desk, Ears, Ended, Event, Guest, Host, Rules, Show, Stage, Visit, Wish};

const LIMIT: Duration = Duration::from_secs(20);

/// Its pictures say which screen was asked for.
#[derive(Default)]
struct Pretend {
    inputs: Mutex<Vec<Input>>,
}

impl Desk for Pretend {
    fn show(&self, stage: Stage) -> Result<()> {
        stage.report(Numbers {
            card: "made up".to_owned(),
            ..Numbers::default()
        });
        stage.tell(ToViewer::Cursor { cursor: Cursor::Text });
        let mut screen = "first".to_owned();
        for id in 1.. {
            for wish in stage.wishes() {
                if let Wish::Screen(wanted) = wish {
                    screen = wanted;
                }
            }
            if stage.is_over() {
                break;
            }
            let header = FrameHeader {
                id,
                width: 64,
                height: 64,
                fps: 60,
            };
            // Before the first path is known, this may fail.
            let _ = send_frame(&stage.connection, header, screen.as_bytes(), 1.);
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }

    fn has_sound(&self) -> bool {
        true
    }

    fn listen(&self, mut send: Ears) -> Result<Box<dyn Send>> {
        struct Ending(#[expect(dead_code, reason = "it only has to go away")] std::sync::mpsc::Sender<()>);
        let (ending, has_ended) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            while has_ended.try_recv() == Err(std::sync::mpsc::TryRecvError::Empty) {
                send(b"music");
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        Ok(Box::new(Ending(ending)))
    }

    fn act(&self, input: Input) {
        self.inputs.lock().unwrap().push(input);
    }
}

struct Pictures(tokio::sync::mpsc::UnboundedSender<String>);

impl Show for Pictures {
    fn show(&mut self, frame: &Frame, _: bool) -> Result<()> {
        let _ = self.0.send(String::from_utf8(frame.data.clone())?);
        Ok(())
    }
}

struct Computer {
    network: Network,
    visitor: Visitor,
}

impl Computer {
    async fn new() -> Self {
        let key = SecretKey::generate();
        let visitor = Visitor {
            device: Uuid::new_v4(),
            key: key.public().to_string(),
            name: "Studio".to_owned(),
            owner: "friend@example.com".to_owned(),
            control: Control::ALL,
        };
        let network = Network::open_at(key, "127.0.0.1:0".parse().unwrap()).await.unwrap();
        Self { network, visitor }
    }

    fn route(&self) -> Route {
        Route {
            key: self.visitor.key.clone(),
            addresses: self.network.addresses().borrow().clone(),
            relay: RelayPass {
                url: String::new(),
                token: String::new(),
            },
        }
    }

    fn visit(&self, host: &Computer) -> Watching {
        let (events, received) = unbounded_channel();
        let (shown, pictures) = unbounded_channel();
        let visit = Visit::start(self.network.clone(), host.route(), events, move || Ok(Pictures(shown)));
        Watching {
            visit,
            events: received,
            pictures,
        }
    }
}

struct Watching {
    visit: Visit,
    events: UnboundedReceiver<Event>,
    pictures: UnboundedReceiver<String>,
}

impl Watching {
    async fn sees(&mut self, wanted: &str) {
        let search = async { while self.pictures.recv().await.expect("the session is over") != wanted {} };
        timeout(LIMIT, search).await.expect("the picture never came");
    }

    async fn end(&mut self) -> Ended {
        let search = async {
            loop {
                if let Event::Ended(ended) = self.events.recv().await.expect("no reason was given") {
                    return ended;
                }
            }
        };
        timeout(LIMIT, search).await.expect("the session never ended")
    }
}

async fn becomes(host: &Host, wanted: &[&Visitor]) {
    let wanted: Vec<_> = wanted.iter().map(|visitor| visitor.device).collect();
    let mut guests = host.guests();
    let is_right = |guests: &Vec<Guest>| guests.iter().map(|guest| guest.device).eq(wanted.iter().copied());
    timeout(LIMIT, guests.wait_for(is_right)).await.unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn sound_comes_only_when_both_want_it() {
    let (own, other) = tokio::join!(Computer::new(), Computer::new());
    let (ruling, rules) = tokio::sync::watch::channel(Rules::default());
    let host = Host::start(own.network.clone(), Arc::new(Pretend::default()), rules);
    host.expect(other.visitor.clone());
    let mut watching = other.visit(&own);
    watching.sees("first").await;
    let (heard, mut sound) = unbounded_channel();
    let listen = |heard: &tokio::sync::mpsc::UnboundedSender<Vec<u8>>| -> Option<Ears> {
        let heard = heard.clone();
        Some(Box::new(move |packet: &[u8]| drop(heard.send(packet.to_vec()))))
    };
    watching.visit.listen(listen(&heard));
    let first = timeout(LIMIT, sound.recv()).await.unwrap().unwrap();
    assert_eq!(first, b"music");
    // The owner no longer shares it.
    let silent = Rules {
        shares_sound: false,
        ..Rules::default()
    };
    ruling.send_replace(silent);
    let quiet = async { while timeout(Duration::from_millis(400), sound.recv()).await.is_ok() {} };
    timeout(LIMIT, quiet).await.expect("it went on");
    ruling.send_replace(Rules::default());
    timeout(LIMIT, sound.recv()).await.unwrap().unwrap();
    // The viewer doesn't want it any more. The picture goes on.
    watching.visit.listen(None);
    let quiet = async {
        while timeout(Duration::from_millis(400), sound.recv())
            .await
            .is_ok_and(|heard| heard.is_some())
        {}
    };
    timeout(LIMIT, quiet).await.expect("it went on");
    watching.visit.choose("second".to_owned());
    watching.sees("second").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_announced_computer_watches_and_controls() {
    let (one, other) = (Computer::new().await, Computer::new().await);
    let desk = Arc::new(Pretend::default());
    let host = Host::start(one.network.clone(), desk.clone(), rules());
    let mut watching = other.visit(&one);
    // The server may be slower than the network.
    tokio::time::sleep(Duration::from_millis(700)).await;
    host.expect(other.visitor.clone());
    watching.sees("first").await;
    becomes(&host, &[&other.visitor]).await;
    watching.visit.choose("second".to_owned());
    watching.sees("second").await;
    let mut has_cursor = false;
    while let Ok(event) = watching.events.try_recv() {
        has_cursor |= event == Event::Cursor(Cursor::Text);
    }
    assert!(has_cursor);

    let press = Input::Key { key: 4, is_down: true };
    watching.visit.act(Input::Move { x: 1, y: 2 });
    watching.visit.act(press);
    let pressed = async {
        while !desk.inputs.lock().unwrap().contains(&press) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    timeout(LIMIT, pressed).await.unwrap();
    // The host has to notice when the network stands still.
    tokio::time::sleep(Duration::from_millis(500)).await;
    // The key is let go although the viewer never said so.
    drop(watching);
    becomes(&host, &[]).await;
    let mut inputs = desk.inputs.lock().unwrap().clone();
    let all = inputs.len();
    inputs.retain(|input| *input != Input::StillHeld);
    assert!(all - inputs.len() >= 5, "{} reminders", all - inputs.len());
    assert_eq!(
        inputs,
        [Input::ReleaseAll, Input::Move { x: 1, y: 2 }, press, Input::ReleaseAll]
    );

    // An announcement counts for one session only.
    let mut again = other.visit(&one);
    assert_eq!(again.end().await, Ended::NotExpected);
}

#[tokio::test(flavor = "multi_thread")]
async fn one_guest_at_a_time() {
    let (one, other, third) = (Computer::new().await, Computer::new().await, Computer::new().await);
    let host = Host::start(one.network.clone(), Arc::new(Pretend::default()), rules());
    host.expect(other.visitor.clone());
    let mut watching = other.visit(&one);
    watching.sees("first").await;
    host.expect(third.visitor.clone());
    assert_eq!(third.visit(&one).end().await, Ended::Busy);
    // The same computer comes back after it lost its connection.
    host.expect(other.visitor.clone());
    let mut back = other.visit(&one);
    back.sees("first").await;
    assert_eq!(watching.end().await, Ended::ByHost);
    becomes(&host, &[&other.visitor]).await;

    // Another computer's dismissal changes nothing.
    host.dismiss(third.visitor.device);
    back.sees("first").await;
    host.dismiss(other.visitor.device);
    assert_eq!(back.end().await, Ended::ByHost);
    becomes(&host, &[]).await;

    host.expect(third.visitor.clone());
    let mut last = third.visit(&one);
    last.sees("first").await;
    drop(host);
    assert_eq!(last.end().await, Ended::ByHost);
}

/// Nobody changes them here.
fn rules() -> tokio::sync::watch::Receiver<Rules> {
    tokio::sync::watch::channel(Rules::default()).1
}

#[tokio::test(flavor = "multi_thread")]
async fn viewers_do_only_what_they_may() {
    let (one, mut other) = (Computer::new().await, Computer::new().await);
    let mouse = Control {
        mouse: true,
        keyboard: false,
    };
    other.visitor.control = mouse;
    let desk = Arc::new(Pretend::default());
    let host = Host::start(one.network.clone(), desk.clone(), rules());
    host.expect(other.visitor.clone());
    let mut watching = other.visit(&one);
    watching.sees("first").await;

    let key = |key| Input::Key { key, is_down: true };
    let place = |x| Input::Move { x, y: 0 };
    let does = async |input| {
        let done = async {
            while !desk.inputs.lock().unwrap().contains(&input) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        timeout(LIMIT, done).await.expect("that was never done");
    };
    // The viewer is a changed program that asks for more than it was given.
    watching.visit.use_only(Control::ALL);
    watching.visit.act(key(4));
    watching.visit.act(place(1));
    does(place(1)).await;
    assert!(!desk.inputs.lock().unwrap().contains(&key(4)));

    host.limit(other.visitor.device, Control::ALL);
    watching.visit.act(key(5));
    does(key(5)).await;
    let before = desk.inputs.lock().unwrap().len();

    // What is held is let go at once, without waiting for the viewer.
    host.limit(other.visitor.device, Control::NOTHING);
    let released = async {
        while !desk.inputs.lock().unwrap()[before..].contains(&Input::ReleaseAll) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    timeout(LIMIT, released).await.unwrap();
    let mut allowed = Vec::new();
    while allowed.last() != Some(&Control::NOTHING) {
        if let Event::Allowed(control) = timeout(LIMIT, watching.events.recv()).await.unwrap().unwrap() {
            allowed.push(control);
        }
    }
    assert_eq!(allowed, [mouse, Control::ALL, Control::NOTHING]);
    for input in [place(2), key(6), Input::MoveBy { x: 1, y: 1 }] {
        watching.visit.act(input);
    }
    watching.sees("first").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let after = desk.inputs.lock().unwrap()[before..].to_vec();
    let is_pressing = |input: &&Input| !matches!(input, Input::ReleaseAll | Input::StillHeld);
    assert_eq!(after.iter().filter(is_pressing).count(), 0, "{after:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_way_is_measured_while_nothing_moves() {
    let (one, other) = (Computer::new().await, Computer::new().await);
    let host = Host::start(one.network.clone(), Arc::new(Pretend::default()), rules());
    host.expect(other.visitor.clone());
    let mut watching = other.visit(&one);
    watching.sees("first").await;
    let answered = async {
        while watching.visit.info().is_none_or(|info| info.host.card != "made up") {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    timeout(LIMIT, answered).await.unwrap();
    let info = watching.visit.info().unwrap();
    assert!(
        info.pictures > 0 && info.received > 0 && info.size == (64, 64),
        "{info:?}"
    );
    assert!(info.round_trip < Duration::from_millis(50), "{info:?}");
}
