//! Two computers meet, on this one. The screen is made up, so this runs everywhere.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::time::timeout;
use uuid::Uuid;
use zestrel_net::{Cursor, Frame, FrameHeader, Input, Network, SecretKey, ToViewer, send_frame};
use zestrel_protocol::{RelayPass, Route, Visitor};
use zestrel_session::{Desk, Ended, Event, Guest, Host, Show, Stage, Visit, Wish};

const LIMIT: Duration = Duration::from_secs(20);

/// Its pictures say which screen was asked for.
#[derive(Default)]
struct Pretend {
    inputs: Mutex<Vec<Input>>,
}

impl Desk for Pretend {
    fn show(&self, stage: Stage) -> Result<()> {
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
async fn an_announced_computer_watches_and_controls() {
    let (one, other) = (Computer::new().await, Computer::new().await);
    let desk = Arc::new(Pretend::default());
    let host = Host::start(one.network.clone(), desk.clone());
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
    let host = Host::start(one.network.clone(), Arc::new(Pretend::default()));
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
