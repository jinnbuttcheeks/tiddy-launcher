//! The thread that looks at what is running, there only while something
//! shows it.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

use super::View;
use super::read::Reader;

/// How soon after the first look the second comes: a load needs two.
const SECOND: Duration = Duration::from_millis(300);
/// The least time between two looks. Over less, a load says nothing.
const LEAST: Duration = Duration::from_millis(200);

enum Order {
    Now,
    Pause(bool),
}

/// How many times only the windows are looked at before everything is
/// looked at again, though no window has changed.
const FULL: u32 = 10;

/// The running thread. Letting this go ends it, and with it every handle
/// and counter it had open.
pub struct Service {
    orders: Sender<Order>,
    pub news: Receiver<View>,
}

impl Service {
    /// Starts to look, `every` so often, and calls `wake` after each look.
    pub fn start(every: Duration, wake: impl Fn() + Send + 'static) -> Self {
        let (orders, taken) = channel();
        let (tell, news) = channel();
        crate::quiet::spawn("tiddy-tasks", move || run(&taken, &tell, every, wake));
        Self { orders, news }
    }

    /// The same for something that only shows which apps are open. It looks
    /// at the windows, `every` so often, and at everything else only when
    /// one of those has changed. It calls `wake` only when there is news,
    /// and never opens the graphics card's counters.
    pub fn light(every: Duration, wake: impl Fn() + Send + 'static) -> Self {
        let (orders, taken) = channel();
        let (tell, news) = channel();
        crate::quiet::spawn("tiddy-open-apps", move || {
            run_light(&taken, &tell, every, wake);
        });
        Self { orders, news }
    }

    /// Looks again at once.
    pub fn now(&self) {
        let _ = self.orders.send(Order::Now);
    }

    /// Stops looking until told otherwise, so that the list stands still.
    pub fn pause(&self, pause: bool) {
        let _ = self.orders.send(Order::Pause(pause));
    }
}

fn run(orders: &Receiver<Order>, tell: &Sender<View>, every: Duration, wake: impl Fn()) {
    let mut reader = Reader::default();
    let mut paused = false;
    let mut looks = 0_u32;
    loop {
        let began = std::time::Instant::now();
        let view = reader.look();
        looks = looks.saturating_add(1);
        if tell.send(view).is_err() {
            return;
        }
        wake();
        if looks == 1 {
            // The owner waits for the first look. The rest is background
            // work, and so is opening the graphics card's counters.
            crate::quiet::background_thread();
            reader.with_gpu();
        }
        let mut wait = if looks == 1 { SECOND } else { every };
        loop {
            let order = if paused {
                orders.recv().map_err(|_| RecvTimeoutError::Disconnected)
            } else {
                orders.recv_timeout(wait)
            };
            match order {
                Ok(Order::Now) | Err(RecvTimeoutError::Timeout) => {
                    std::thread::sleep(LEAST.saturating_sub(began.elapsed()));
                    break;
                }
                Ok(Order::Pause(pause)) => {
                    paused = pause;
                    if !pause {
                        break;
                    }
                    wait = every;
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }
}

fn run_light(orders: &Receiver<Order>, tell: &Sender<View>, every: Duration, wake: impl Fn()) {
    let mut reader = Reader::default();
    let mut seen = None;
    let mut asked = false;
    let mut same = 0;
    loop {
        let windows = super::read::windows();
        same += 1;
        if asked || same >= FULL || seen.as_ref() != Some(&windows) {
            let first = seen.is_none();
            (seen, asked, same) = (Some(windows), false, 0);
            if tell.send(reader.look()).is_err() {
                return;
            }
            wake();
            if first {
                crate::quiet::background_thread();
            }
        }
        match orders.recv_timeout(every) {
            Ok(Order::Now) => {
                asked = true;
                std::thread::sleep(LEAST);
            }
            Ok(Order::Pause(_)) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_light_one_answers_when_asked_and_ends_when_let_go() {
        let (woke, wakes) = channel();
        let service = Service::light(Duration::from_secs(60), move || {
            let _ = woke.send(());
        });
        let wait = Duration::from_secs(20);
        wakes.recv_timeout(wait).expect("a look");
        service.now();
        wakes.recv_timeout(wait).expect("a look when asked");
        let view = service.news.try_iter().last().expect("a view");
        assert!(view.processes().count() > 0 && view.totals.gpu.is_none());
        drop(service);
        assert_eq!(
            wakes.recv_timeout(wait),
            Err(RecvTimeoutError::Disconnected)
        );
    }

    #[test]
    fn it_looks_while_it_is_wanted_and_ends_when_let_go() {
        let (woke, wakes) = channel();
        let service = Service::start(Duration::from_secs(60), move || {
            let _ = woke.send(());
        });
        let wait = Duration::from_secs(20);
        // The second look comes soon after the first, for the loads.
        for _ in 0..2 {
            wakes.recv_timeout(wait).expect("a look");
        }
        assert!(
            service
                .news
                .try_iter()
                .last()
                .expect("a view")
                .totals
                .cpu
                .is_some()
        );
        service.now();
        wakes.recv_timeout(wait).expect("a look when asked");
        drop(service);
        // The thread lets its end of the line go when it ends.
        assert_eq!(
            wakes.recv_timeout(wait),
            Err(RecvTimeoutError::Disconnected)
        );
    }
}
