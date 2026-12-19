use std::io::{self, BufRead};
use std::thread;
use std::time::Instant;

use futures::channel::mpsc::{self, UnboundedSender};

use super::wire;
use crate::ui::Order;

pub fn serve(ready: impl FnOnce() + 'static) -> anyhow::Result<()> {
    let (orders, received) = mpsc::unbounded();
    thread::Builder::new()
        .name("qol-explorer-orders".into())
        .spawn(move || read_orders(io::stdin().lock(), &orders))?;
    crate::ui::serve(received, ready)
}

fn read_orders(input: impl BufRead, orders: &UnboundedSender<Order>) {
    for line in input.lines() {
        let Ok(line) = line else {
            break;
        };
        let Some(order) = wire::order(&line, wire::now_ms(), Instant::now()) else {
            log::warn!("the kept ready Explorer got an order it does not know: {line}");
            continue;
        };
        if orders.unbounded_send(order).is_err() {
            return;
        }
    }
}
