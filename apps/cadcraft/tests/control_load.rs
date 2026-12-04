//! Run against a disposable native app with `--control PORT`, using its session token.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

struct Client {
    wire: BufReader<TcpStream>,
    token: String,
    id: u64,
}

impl Client {
    fn connect(port: u16) -> Self {
        let wire = TcpStream::connect(("127.0.0.1", port)).unwrap();
        wire.set_nodelay(true).unwrap();
        wire.set_read_timeout(Some(Duration::from_secs(65))).unwrap();
        Self { wire: BufReader::new(wire), token: cadcraft_mcp::control_token::read(port).unwrap(), id: 0 }
    }

    fn send(&mut self, method: &str, params: Value) {
        self.id += 1;
        let line = json!({"id": self.id, "token": self.token, "method": method, "params": params});
        self.wire.get_mut().write_all(format!("{line}\n").as_bytes()).unwrap();
    }

    fn receive(&mut self) -> Value {
        let mut line = String::new();
        self.wire.read_line(&mut line).unwrap();
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["id"], self.id);
        assert_eq!(reply["ok"], true, "{reply}");
        reply["result"].clone()
    }

    fn call(&mut self, method: &str, params: Value) -> (Value, Duration) {
        let start = Instant::now();
        self.send(method, params);
        (self.receive(), start.elapsed())
    }

    fn command(&mut self, command: &str, params: Value) -> (Value, Duration) {
        self.call("engine.execute", json!({"command": command, "params": params}))
    }

    fn count(&mut self) -> usize {
        self.call("drawing.inspect", json!({"entities": true, "limit": 1000})).0["entities"].as_array().unwrap().len()
    }
}

fn report(name: &str, mut times: Vec<Duration>) -> Duration {
    times.sort_unstable();
    let p95 = times[(times.len() * 95).div_ceil(100) - 1];
    eprintln!("{name} (n={}): p95 {p95:?}, max {:?}", times.len(), times.last().unwrap());
    p95
}

#[test]
#[ignore = "requires a disposable native app and AXIAL_QA_PORT"]
fn authenticated_load_and_solid() {
    let port = std::env::var("AXIAL_QA_PORT").unwrap().parse().unwrap();
    let mut client = Client::connect(port);
    client.command("new", json!({}));
    let reads = (0..1000).map(|_| client.command("view.get", json!({})).1).collect();
    let writes = (0..100).map(|i| client.command("point", json!({"at": [i, 0]})).1).collect();
    let alternating = (0..100)
        .map(|i| if i % 2 == 0 { client.call("drawing.inspect", json!({})).1 } else { client.command("point", json!({"at": [i, 1]})).1 })
        .collect();
    assert_eq!(client.count(), 150);
    let bursts = std::thread::scope(|scope| {
        let clients = (0..4)
            .map(|connection| {
                scope.spawn(move || {
                    let mut client = Client::connect(port);
                    (0..50)
                        .map(|i| {
                            if connection == 0 {
                                client.command("view.set", json!({"center": [i, 0], "height": 100})).1
                            } else if i % 5 == 0 {
                                client.command("point", json!({"at": [i, connection + 1]})).1
                            } else {
                                client.call("drawing.inspect", json!({})).1
                            }
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect::<Vec<_>>();
        clients.into_iter().flat_map(|worker| worker.join().unwrap()).collect()
    });
    assert_eq!(client.count(), 180);
    let mut disconnected = Client::connect(port);
    disconnected.send("engine.execute", json!({"command": "point", "params": {"at": [0, 4]}}));
    drop(disconnected);
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if client.count() == 181 {
            break;
        }
        assert!(Instant::now() < deadline, "the submitted point did not appear exactly once");
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_millis(250));
    assert_eq!(client.count(), 181);
    client.call("engine.commands", json!({}));
    let fresh = (0..40).map(|_| Client::connect(port).call("drawing.inspect", json!({})).1).collect();

    for (name, times) in
        [("reads", reads), ("writes", writes), ("alternating", alternating), ("camera and burst", bursts), ("fresh connections", fresh)]
    {
        assert!(report(name, times) < Duration::from_millis(100), "{name}");
    }

    client.command("new", json!({}));
    let (box_result, box_time) = client.command("solid.box", json!({"size": [60, 40, 5]}));
    let (cylinder, cylinder_time) = client.command("solid.cylinder", json!({"center": [30, 20, -1], "radius": 5, "height": 7}));
    let (solid, subtraction, camera) = std::thread::scope(|scope| {
        let job = scope
            .spawn(|| client.command("solid.subtract", json!({"target": box_result["handle"], "tool": cylinder["handle"], "delete_operands": true})));
        let mut observer = Client::connect(port);
        let mut samples = Vec::new();
        std::thread::sleep(Duration::from_millis(100));
        while !job.is_finished() {
            samples.push(observer.command("view.set", json!({"center": [samples.len(), 0], "height": 100})).1);
            std::thread::sleep(Duration::from_millis(50));
        }
        let (solid, subtraction) = job.join().unwrap();
        (solid, subtraction, samples)
    });
    let query = json!({"handle": solid["handle"]});
    let (metrics, metrics_time) = client.command("query.metrics", query.clone());
    eprintln!("box {box_time:?}, cylinder {cylinder_time:?}, subtract {subtraction:?}, metrics {metrics_time:?}");
    assert!(camera.len() > 1, "no camera progress during subtraction");
    assert!(report("camera during subtraction", camera) < Duration::from_millis(100));
    assert_eq!(client.count(), 1);
    let expected = 12_000.0 - 125.0 * std::f64::consts::PI;
    assert!((metrics["volume"].as_f64().unwrap() - expected).abs() < 5.0, "{metrics}");
    let repeats = (0..10)
        .map(|_| {
            let (repeated, elapsed) = client.command("query.metrics", query.clone());
            assert_eq!(repeated, metrics);
            elapsed
        })
        .collect();
    assert!(report("cached metrics", repeats) < Duration::from_millis(100));
    client.command("undo", json!({}));
    assert_eq!(client.count(), 2);
    client.command("redo", json!({}));
    assert_eq!(client.count(), 1);
    assert_eq!(client.command("query.metrics", query).0, metrics);
}
