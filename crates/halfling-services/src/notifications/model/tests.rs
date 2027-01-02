use super::*;

/// A center and a clock.
struct Scene {
    center: Center,
    start: Instant,
    now: Instant,
}

impl Scene {
    fn new() -> Self {
        let start = Instant::now();
        Self {
            center: Center::new(false),
            start,
            now: start,
        }
    }

    /// Moves the clock to `ms` after the start and expires.
    fn at(&mut self, ms: u64) -> Vec<Signal> {
        self.now = self.start + Duration::from_millis(ms);
        self.center.expire(self.now)
    }

    fn send(&mut self, n: Notification) -> u32 {
        self.full(n, 0, -1).0
    }

    fn full(&mut self, n: Notification, replaces: u32, timeout: i32) -> (u32, Vec<Signal>) {
        self.center.notify(n, replaces, timeout, ":1.5", self.now)
    }

    fn popups(&self) -> Vec<u32> {
        ids(&self.center.popups())
    }

    fn history(&self) -> Vec<u32> {
        ids(&self.center.history())
    }

    fn limits(&mut self, max_visible: usize, history_max: usize) -> Vec<Signal> {
        let limits = Limits {
            max_visible,
            history_max,
            ..Limits::default()
        };
        self.center.set_limits(limits, self.now)
    }
}

fn ids(shown: &[Shown]) -> Vec<u32> {
    shown.iter().map(|s| s.notification.id).collect()
}

fn note() -> Notification {
    Notification {
        app_name: "app".into(),
        summary: "s".into(),
        ..Notification::default()
    }
}

fn critical() -> Notification {
    Notification {
        urgency: Urgency::Critical,
        ..note()
    }
}

fn transient() -> Notification {
    Notification {
        transient: true,
        ..note()
    }
}

fn with_actions(keys: &[&str]) -> Notification {
    Notification {
        actions: keys
            .iter()
            .map(|key| Action {
                key: (*key).into(),
                label: "l".into(),
            })
            .collect(),
        ..note()
    }
}

use Reason::{Closed, Dismissed, Expired};

#[test]
fn the_timeout_is_the_senders_or_the_configured_one() {
    let configured = Duration::from_secs(5);
    for urgency in [Urgency::Low, Urgency::Normal] {
        assert_eq!(timeout(-1, urgency, configured), Some(configured));
        assert_eq!(timeout(i32::MIN, urgency, configured), Some(configured));
        assert_eq!(timeout(0, urgency, configured), None);
        assert_eq!(
            timeout(200, urgency, configured),
            Some(Duration::from_millis(200))
        );
    }
    for given in [-1, 0, 200] {
        assert_eq!(timeout(given, Urgency::Critical, configured), None);
    }
}

#[test]
fn a_popup_expires_and_stays_in_the_list() {
    let mut scene = Scene::new();
    let id = scene.send(note());
    assert_eq!(
        scene.center.next_deadline(),
        Some(scene.start + Duration::from_secs(5))
    );
    assert_eq!(scene.at(4999), []);
    assert_eq!(scene.popups(), [id]);
    assert_eq!(scene.at(5000), [Signal::Closed(id, Expired)]);
    assert_eq!(scene.popups(), Vec::<u32>::new());
    assert_eq!(scene.history(), [id]);
    assert_eq!(scene.center.next_deadline(), None);
    // Its sender has been told once.
    assert_eq!(scene.center.dismiss(id, scene.now), Some(vec![]));
    assert_eq!(scene.history(), Vec::<u32>::new());
}

#[test]
fn critical_and_zero_timeouts_stay() {
    let mut scene = Scene::new();
    scene.full(critical(), 0, 100);
    scene.full(note(), 0, 0);
    assert_eq!(scene.center.next_deadline(), None);
    assert_eq!(scene.at(3_600_000), []);
    assert_eq!(scene.popups().len(), 2);
}

#[test]
fn hovering_pauses_the_time() {
    let mut scene = Scene::new();
    let id = scene.send(note());
    scene.at(3000);
    scene.center.hover(id, true, scene.now);
    assert_eq!(scene.center.next_deadline(), None);
    assert_eq!(scene.at(60_000), []);
    scene.center.hover(id, false, scene.now);
    assert_eq!(scene.at(61_999), []);
    assert_eq!(scene.at(62_000), [Signal::Closed(id, Expired)]);
}

#[test]
fn held_popups_are_out_of_sight_and_keep_their_time() {
    let mut scene = Scene::new();
    let first = scene.send(note());
    scene.at(1000);
    scene.center.set_held(true, scene.now);
    assert_eq!(scene.popups(), Vec::<u32>::new());
    let second = scene.send(note());
    assert_eq!(scene.at(100_000), []);
    scene.center.set_held(false, scene.now);
    assert_eq!(scene.popups(), [second, first]);
    assert_eq!(scene.at(104_000), [Signal::Closed(first, Expired)]);
    assert_eq!(scene.at(105_000), [Signal::Closed(second, Expired)]);
}

#[test]
fn critical_ones_show_while_others_are_held() {
    let mut scene = Scene::new();
    let normal = scene.send(note());
    let before = scene.send(critical());
    scene.center.set_held(true, scene.now);
    assert_eq!(scene.popups(), [before]);
    // Also one that arrives then, even with every place taken.
    let others: Vec<_> = (0..3).map(|_| scene.send(note())).collect();
    let during = scene.send(critical());
    assert_eq!(scene.popups(), [during, before]);
    assert_eq!(scene.at(100_000), []);
    scene.center.set_held(false, scene.now);
    assert_eq!(scene.popups(), [during, before, normal]);
    assert!(!others.is_empty());
}

#[test]
fn only_so_many_are_up_and_the_rest_follow_in_order() {
    let mut scene = Scene::new();
    let ids: Vec<_> = (0..20).map(|_| scene.send(note())).collect();
    // The first three, newest on top.
    assert_eq!(scene.popups(), [ids[2], ids[1], ids[0]]);
    scene.center.dismiss(ids[1], scene.now);
    assert_eq!(scene.popups(), [ids[3], ids[2], ids[0]]);
    // Waiting costs no time: each gets its own.
    assert_eq!(scene.at(5000).len(), 3);
    assert_eq!(scene.popups(), [ids[6], ids[5], ids[4]]);
    assert_eq!(scene.at(9999), []);
    for step in 2..8 {
        scene.at(step * 5000);
    }
    assert_eq!(scene.popups(), Vec::<u32>::new());
    assert_eq!(scene.history().len(), 19);
}

#[test]
fn a_critical_one_does_not_wait_behind_others() {
    let mut scene = Scene::new();
    let ids: Vec<_> = (0..3).map(|_| scene.send(note())).collect();
    let urgent = scene.send(critical());
    assert_eq!(scene.popups(), [urgent, ids[1], ids[0]]);
    // The one that made room comes back first.
    scene.center.dismiss(ids[0], scene.now);
    assert_eq!(scene.popups(), [urgent, ids[2], ids[1]]);
    // Critical ones do not displace each other.
    let more: Vec<_> = (0..3).map(|_| scene.send(critical())).collect();
    assert_eq!(scene.popups(), [more[1], more[0], urgent]);
    // Fewer places: the youngest wait.
    scene.limits(1, 50);
    assert_eq!(scene.popups(), [urgent]);
}

#[test]
fn replacing_changes_the_card_where_it_is() {
    let mut scene = Scene::new();
    let first = scene.send(note());
    let second = scene.send(note());
    scene.at(4000);
    let mut new = note();
    new.summary = "new".into();
    assert_eq!(scene.full(new, first, -1), (first, vec![]));
    assert_eq!(scene.popups(), [second, first]);
    assert_eq!(scene.center.popups()[1].notification.summary, "new");
    // Latest in the list, with its time anew.
    assert_eq!(scene.history(), [first, second]);
    assert_eq!(scene.at(5000), [Signal::Closed(second, Expired)]);
    assert_eq!(scene.at(8999), []);
    assert_eq!(scene.at(9000), [Signal::Closed(first, Expired)]);
    // After it has expired, a replacement is up again, and can end again.
    scene.full(note(), first, -1);
    assert_eq!(scene.popups(), [first]);
    assert_eq!(scene.at(14_000), [Signal::Closed(first, Expired)]);
    assert_eq!(scene.history(), [first, second]);
}

#[test]
fn ids_are_not_given_twice() {
    let mut scene = Scene::new();
    // An id nobody was given is taken as asked, and then avoided.
    assert_eq!(scene.full(note(), 2, -1).0, 2);
    assert_eq!(scene.send(note()), 1);
    assert_eq!(scene.send(note()), 3);
    scene.center.last_id = u32::MAX - 1;
    assert_eq!(scene.send(note()), u32::MAX);
    assert_eq!(scene.send(note()), 4);
}

#[test]
fn each_way_of_ending_has_its_reason() {
    let mut scene = Scene::new();
    let closed = scene.send(note());
    let dismissed = scene.send(note());
    let expired = scene.send(note());
    assert_eq!(
        scene.center.close(closed, scene.now),
        [Signal::Closed(closed, Closed)]
    );
    assert_eq!(
        scene.center.dismiss(dismissed, scene.now),
        Some(vec![Signal::Closed(dismissed, Dismissed)])
    );
    assert_eq!(scene.at(5000), [Signal::Closed(expired, Expired)]);
    // Taken back after it expired: gone from the list, and nothing more said.
    assert_eq!(scene.center.close(expired, scene.now), []);
    assert_eq!(scene.history(), Vec::<u32>::new());
    assert_eq!(scene.center.close(99, scene.now), []);
    assert_eq!(scene.center.dismiss(99, scene.now), None);
}

#[test]
fn actions_are_told_to_a_sender_that_is_there() {
    let mut scene = Scene::new();
    let id = scene.send(with_actions(&["default", "reply"]));
    assert_eq!(scene.center.invoke(id, "nothing", scene.now), []);
    assert_eq!(
        scene.center.invoke(id, "reply", scene.now),
        [
            Signal::Action(id, "reply".into()),
            Signal::Closed(id, Dismissed)
        ]
    );
    assert_eq!(scene.history(), Vec::<u32>::new());

    // A click on the card.
    let id = scene.send(with_actions(&["default"]));
    assert_eq!(
        scene.center.activate(id, scene.now),
        [
            Signal::Action(id, "default".into()),
            Signal::Closed(id, Dismissed)
        ]
    );
    let id = scene.send(with_actions(&["reply"]));
    assert_eq!(
        scene.center.activate(id, scene.now),
        [Signal::Closed(id, Dismissed)]
    );

    // Still usable from the list once the popup is gone.
    let id = scene.send(with_actions(&["reply"]));
    scene.at(5000);
    assert_eq!(
        scene.center.invoke(id, "reply", scene.now),
        [Signal::Action(id, "reply".into())]
    );
    assert_eq!(scene.history(), Vec::<u32>::new());

    // A resident one stays.
    let mut resident = with_actions(&["default"]);
    resident.resident = true;
    let id = scene.send(resident);
    assert_eq!(
        scene.center.activate(id, scene.now),
        [Signal::Action(id, "default".into())]
    );
    assert_eq!((scene.popups(), scene.history()), (vec![id], vec![id]));

    // Not once the sender has gone.
    assert!(scene.center.sender_gone(":1.5"));
    assert!(!scene.center.history()[0].live);
    assert_eq!(scene.center.invoke(id, "default", scene.now), []);
    assert_eq!(
        scene.center.activate(id, scene.now),
        [Signal::Closed(id, Dismissed)]
    );
}

#[test]
fn transient_ones_never_enter_the_list() {
    let mut scene = Scene::new();
    let id = scene.send(transient());
    assert_eq!((scene.popups(), scene.history()), (vec![id], vec![]));
    assert_eq!(scene.center.unread(), 0);
    assert_eq!(scene.at(5000), [Signal::Closed(id, Expired)]);
    assert_eq!(scene.center.dismiss(id, scene.now), None);

    // Also when it replaces one that was listed.
    let id = scene.send(note());
    scene.full(transient(), id, -1);
    assert_eq!(scene.history(), Vec::<u32>::new());
    assert_eq!(scene.popups(), [id]);
}

#[test]
fn do_not_disturb_keeps_all_but_critical_off_the_screen() {
    let mut scene = Scene::new();
    let before = scene.send(note());
    let passing = scene.send(transient());
    assert_eq!(
        scene.center.set_do_not_disturb(true, scene.now),
        [Signal::Closed(passing, Expired)]
    );
    assert_eq!((scene.popups(), scene.history()), (vec![], vec![before]));
    let (quiet, signals) = scene.full(note(), 0, -1);
    assert_eq!(signals, []);
    let urgent = scene.send(critical());
    assert_eq!(scene.popups(), [urgent]);
    assert_eq!(scene.history(), [urgent, quiet, before]);
    // Nothing to show and nowhere to keep it.
    let (lost, signals) = scene.full(transient(), 0, -1);
    assert_eq!(signals, [Signal::Closed(lost, Expired)]);
    // Unseen ones have no time running.
    assert_eq!(scene.at(60_000), []);
    // Turning it off brings nothing back up.
    scene.center.set_do_not_disturb(false, scene.now);
    assert_eq!(scene.popups(), [urgent]);
    assert_eq!(
        scene.center.dismiss(quiet, scene.now),
        Some(vec![Signal::Closed(quiet, Dismissed)])
    );
}

#[test]
fn the_list_is_capped() {
    let mut scene = Scene::new();
    scene.limits(1, 3);
    scene.center.set_do_not_disturb(true, scene.now);
    let ids: Vec<_> = (0..3).map(|_| scene.send(note())).collect();
    let (fourth, signals) = scene.full(note(), 0, -1);
    assert_eq!(signals, [Signal::Closed(ids[0], Expired)]);
    assert_eq!(scene.history(), [fourth, ids[2], ids[1]]);
    // One that leaves the list but is still to be shown is not over.
    scene.center.set_do_not_disturb(false, scene.now);
    scene.limits(1, 0);
    assert_eq!(scene.history(), Vec::<u32>::new());
    let id = scene.send(note());
    let next = scene.send(note());
    assert_eq!((scene.popups(), scene.history()), (vec![id], vec![]));
    scene.center.dismiss(id, scene.now);
    assert_eq!(scene.popups(), [next]);
}

#[test]
fn a_flood_is_bounded() {
    let mut scene = Scene::new();
    for _ in 0..1000 {
        scene.send(note());
        scene.send(transient());
    }
    assert!(scene.center.entries.len() <= 50 + MOST_WAITING + 3);
    assert_eq!(scene.popups().len(), 3);
}

#[test]
fn a_flood_of_critical_ones_is_bounded() {
    let mut scene = Scene::new();
    let first = scene.send(note());
    for _ in 0..1000 {
        scene.send(critical());
    }
    assert!(scene.center.entries.len() <= 50 + MOST_WAITING + 4);
    assert_eq!(scene.popups().len(), 3);
    // They do not push out the others that wait.
    assert!(scene.center.position(first).is_some());
    // All of it can be cleared, also what the list was too short for.
    scene.center.clear(scene.now);
    assert!(scene.center.entries.is_empty());
}

#[test]
fn unread_until_the_list_is_opened() {
    let mut scene = Scene::new();
    scene.send(note());
    scene.send(note());
    assert_eq!(scene.center.unread(), 2);
    scene.center.set_list_open(true);
    assert_eq!(scene.center.unread(), 0);
    scene.send(note());
    assert_eq!(scene.center.unread(), 0);
    scene.center.set_list_open(false);
    let id = scene.send(note());
    assert_eq!(scene.center.unread(), 1);
    assert!(scene.center.history()[0].unread);
    scene.center.dismiss(id, scene.now);
    assert_eq!(scene.center.unread(), 0);
}

#[test]
fn clearing_dismisses_the_list() {
    let mut scene = Scene::new();
    let first = scene.send(note());
    scene.at(5000);
    let second = scene.send(note());
    let passing = scene.send(transient());
    assert_eq!(
        scene.center.clear(scene.now),
        [Signal::Closed(second, Dismissed)]
    );
    assert_eq!(scene.history(), Vec::<u32>::new());
    assert_eq!(scene.popups(), [passing]);
    assert_eq!(scene.center.dismiss(first, scene.now), None);
}

#[test]
fn the_list_is_grouped_by_application() {
    let mut scene = Scene::new();
    let from = |app: &str| Notification {
        app_name: app.into(),
        ..note()
    };
    let a = scene.send(from("a"));
    let b = scene.send(from("b"));
    let c = scene.send(from("a"));
    let history = scene.center.history();
    let groups: Vec<_> = grouped(&history)
        .into_iter()
        .map(|(app, entries)| {
            let ids: Vec<_> = entries.iter().map(|s| s.notification.id).collect();
            (app.to_owned(), ids)
        })
        .collect();
    assert_eq!(
        groups,
        [("a".to_owned(), vec![c, a]), ("b".to_owned(), vec![b])]
    );
}

#[test]
fn a_recordings_hold_is_not_do_not_disturb_and_does_not_outlive_it() {
    let mut scene = Scene::new();
    scene.send(note());
    scene.center.set_silenced(true, scene.now);
    assert!(scene.popups().is_empty());
    assert!(!scene.center.do_not_disturb());
    let held = scene.send(note());
    assert!(scene.popups().is_empty() && scene.history().contains(&held));
    scene.center.set_silenced(false, scene.now);
    let after = scene.send(note());
    assert_eq!(scene.popups(), [after]);

    // The person's own stays as they set it.
    scene.center.set_do_not_disturb(true, scene.now);
    scene.center.set_silenced(true, scene.now);
    scene.center.set_silenced(false, scene.now);
    assert!(scene.center.do_not_disturb() && scene.popups().is_empty());
    // A new shell starts with nothing held.
    let mut fresh = Center::new(false);
    fresh.notify(note(), 0, -1, ":1.5", scene.now);
    assert_eq!(fresh.popups().len(), 1);
}

#[test]
fn a_private_message_says_only_that_there_is_one() {
    let mut scene = Scene::new();
    let message = Notification {
        app_name: "Element".into(),
        desktop_entry: Some("element-desktop".into()),
        app_icon: Some("/tmp/avatar.png".into()),
        image_path: Some("/tmp/avatar.png".into()),
        summary: "Somebody".into(),
        body: Body {
            markup: "secret".into(),
            text: "secret".into(),
            has_links: false,
        },
        ..Notification::default()
    };
    let id = scene.send(message.clone());
    let other = scene.send(note());
    let private = |all, app: &str| Private {
        all,
        apps: vec![app.into()],
    };
    for by in ["Element-Desktop", "element"] {
        scene.center.set_private(private(false, by));
        for shown in [scene.center.popups(), scene.center.history()] {
            let said = format!("{shown:?}");
            assert!(said.contains("New message") && said.contains("Element"));
            for word in ["Somebody", "secret", "avatar"] {
                assert!(!said.contains(word), "{said}");
            }
        }
        assert_eq!(scene.center.get(other).unwrap().notification.summary, "s");
    }
    scene.center.set_private(private(true, "x"));
    assert_ne!(scene.center.get(other).unwrap().notification.summary, "s");
    // It is only not shown.
    scene.center.set_private(Private::default());
    let shown = scene.center.get(id).unwrap();
    assert_eq!(shown.notification.summary, "Somebody");
}

#[test]
fn the_token_comes_before_the_action_and_before_the_close() {
    let mut scene = Scene::new();
    let id = scene.send(with_actions(&["default", "reply"]));
    let signals = with_token(scene.center.invoke(id, "reply", scene.now), Some("t0k"));
    assert_eq!(
        signals,
        [
            Signal::Token(id, "t0k".into()),
            Signal::Action(id, "reply".into()),
            Signal::Closed(id, Dismissed)
        ]
    );
    // Nothing invoked, nothing to hand it to.
    assert_eq!(
        with_token(vec![Signal::Closed(id, Dismissed)], Some("t")),
        [Signal::Closed(id, Dismissed)]
    );
    // No token, or an empty one: as it was.
    let action = vec![Signal::Action(id, "reply".into())];
    assert_eq!(with_token(action.clone(), None), action);
    assert_eq!(with_token(action.clone(), Some("")), action);
}
