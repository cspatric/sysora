use super::{Rng, WORDS, camel, kebab, snake};

fn ip(rng: &mut Rng) -> String {
    format!(
        "{}.{}.{}.{}",
        rng.range(1, 223),
        rng.range(0, 255),
        rng.range(0, 255),
        rng.range(1, 254)
    )
}

fn timestamp(rng: &mut Rng) -> String {
    format!(
        "2026-12-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        rng.range(1, 28),
        rng.range(0, 23),
        rng.range(0, 59),
        rng.range(0, 59),
        rng.range(0, 999)
    )
}

fn sentence(rng: &mut Rng) -> String {
    let count = rng.range(3, 9);
    (0..count).map(|_| *rng.pick(WORDS)).collect::<Vec<_>>().join(" ")
}

fn pod(rng: &mut Rng) -> String {
    format!(
        "{}-{}-{}",
        kebab(rng, 2),
        rng.text("0123456789abcdf", 9),
        rng.text("bcdfghjklmnpqrstvwxz2456789", 5)
    )
}

fn path(rng: &mut Rng) -> String {
    match rng.below(6) {
        0 => format!("/var/lib/docker/overlay2/{}/merged", rng.hex(64)),
        1 => format!("/sys/fs/cgroup/system.slice/docker-{}.scope/memory.max", rng.hex(64)),
        2 => format!(
            "/usr/lib/x86_64-linux-gnu/lib{}.so.{}.{}.{}",
            rng.pick(WORDS),
            rng.range(0, 9),
            rng.range(0, 30),
            rng.range(0, 9)
        ),
        3 => format!(
            "/var/lib/kubelet/pods/{}/volumes/kubernetes.io~secret/{}-token-{}",
            rng.uuid(),
            kebab(rng, 1),
            rng.text("bcdfghjklmnpqrstvwxz2456789", 5)
        ),
        4 => {
            format!("/opt/{}/releases/{}/bin/{}", kebab(rng, 2), rng.number(1, 400), snake(rng, 2))
        }
        _ => format!("/home/{}/.cache/{}/{}", rng.pick(WORDS), kebab(rng, 2), rng.hex(16)),
    }
}

fn system_line(rng: &mut Rng, index: usize) -> String {
    match index {
        0 => format!(
            "[{:>10}.{:06}] EXT4-fs (sda{}): mounted filesystem with ordered data mode. Opts: (null)",
            rng.range(1, 99999),
            rng.range(0, 999_999),
            rng.range(1, 4)
        ),
        1 => format!(
            "[{:>10}.{:06}] Out of memory: Killed process {} ({}) total-vm:{}kB, anon-rss:{}kB, file-rss:0kB, shmem-rss:0kB, UID:{} pgtables:{}kB oom_score_adj:0",
            rng.range(1, 99999),
            rng.range(0, 999_999),
            rng.range(100, 99999),
            rng.pick(WORDS),
            rng.range(1000, 9_999_999),
            rng.range(1000, 999_999),
            rng.range(0, 1000),
            rng.range(100, 9999)
        ),
        2 => format!(
            "{} - - [18/Dec/2026:{:02}:{:02}:{:02} +0000] \"GET /api/v1/{}/{}/orders/{}?page={}&sort={} HTTP/1.1\" {} {} \"-\" \"Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36\"",
            ip(rng),
            rng.range(0, 23),
            rng.range(0, 59),
            rng.range(0, 59),
            rng.pick(WORDS),
            rng.range(1, 99999),
            rng.uuid(),
            rng.range(1, 50),
            rng.pick(WORDS),
            rng.pick(&["200", "201", "204", "301", "404", "500"]),
            rng.range(10, 99999)
        ),
        3 => format!("systemd[1]: Started {}.service - {}.", kebab(rng, 2), sentence(rng)),
        4 => format!(
            "systemd[1]: {}.service: Main process exited, code=exited, status={}/{}",
            kebab(rng, 2),
            rng.range(1, 3),
            rng.pick(&["FAILURE", "SUCCESS", "n/a"])
        ),
        5 => format!(
            "\tat com.{}.{}.{}.{}({}.java:{})",
            rng.pick(WORDS),
            rng.pick(WORDS),
            camel(rng, 2),
            snake(rng, 1),
            camel(rng, 2),
            rng.range(10, 900)
        ),
        6 => format!(
            "{{\"level\":\"info\",\"ts\":\"{}\",\"logger\":\"{}\",\"msg\":\"{}\",\"request_id\":\"{}\",\"trace_id\":\"{}\",\"span_id\":\"{}\",\"duration_ms\":{}}}",
            timestamp(rng),
            snake(rng, 2),
            sentence(rng),
            rng.uuid(),
            rng.hex(32),
            rng.hex(16),
            rng.range(1, 5000)
        ),
        7 => format!(
            "ts={} level=info msg=\"{}\" component={} pod={} container_id={} duration={}ms status={}",
            timestamp(rng),
            sentence(rng),
            kebab(rng, 2),
            pod(rng),
            rng.hex(12),
            rng.range(1, 2000),
            rng.pick(&["200", "404", "500"])
        ),
        8 => format!(
            "Pulling image \"registry.example.com/{}/{}@sha256:{}\"",
            kebab(rng, 1),
            kebab(rng, 2),
            rng.hex(64)
        ),
        9 => format!("Successfully assigned default/{} to node-{}", pod(rng), rng.range(1, 40)),
        10 => format!(
            "Back-off restarting failed container {} in pod {}_default({})",
            kebab(rng, 2),
            pod(rng),
            rng.uuid()
        ),
        _ => format!("docker-{}.scope: Deactivated successfully.", rng.hex(64)),
    }
}

fn service_line(rng: &mut Rng, index: usize) -> String {
    match index {
        12 => format!("{} {} {}", timestamp(rng), "INFO", path(rng)),
        13 => format!(
            "Accepted publickey for {} from {} port {} ssh2: ED25519 SHA256:{}",
            rng.pick(WORDS),
            ip(rng),
            rng.range(1024, 65535),
            rng.text(super::BASE64_URL, 43).replace('_', "A").replace('-', "B")
        ),
        14 => format!(
            "http_request_duration_seconds_bucket{{le=\"0.5\",handler=\"/api/v1/{}\",method=\"get\"}} {}",
            rng.pick(WORDS),
            rng.range(1, 99999)
        ),
        15 => format!(
            "SELECT {}, {} FROM {} WHERE {} = '{}' AND created_at > '2026-12-18 10:00:00' LIMIT {}",
            snake(rng, 1),
            snake(rng, 2),
            snake(rng, 2),
            snake(rng, 1),
            rng.pick(WORDS),
            rng.range(1, 500)
        ),
        16 => format!(
            "  File \"/usr/lib/python3/dist-packages/{}/{}.py\", line {}, in {}",
            rng.pick(WORDS),
            snake(rng, 2),
            rng.range(1, 900),
            snake(rng, 2)
        ),
        17 => format!(
            "goroutine {} [running]:\nmain.(*{}).{}(0xc000{}, 0x{})",
            rng.range(1, 400),
            camel(rng, 2),
            camel(rng, 1),
            rng.hex(6),
            rng.hex(8)
        ),
        18 => format!(
            "Setting up {}-{} ({}.{}.{}-{}ubuntu{}) ...",
            rng.pick(WORDS),
            kebab(rng, 1),
            rng.range(0, 9),
            rng.range(0, 30),
            rng.range(0, 20),
            rng.range(1, 9),
            rng.range(1, 5)
        ),
        19 => format!("(root) CMD (/usr/local/bin/{}.sh >/dev/null 2>&1)", kebab(rng, 2)),
        20 => format!(
            "memory: used={}MB total={}MB percent={}.{}",
            rng.range(100, 16000),
            rng.range(16000, 32000),
            rng.range(1, 99),
            rng.range(0, 9)
        ),
        21 => format!(
            "created i-0{} in vpc-{} subnet-{} ami-0{}",
            rng.hex(16),
            rng.hex(8),
            rng.hex(8),
            rng.hex(16)
        ),
        22 => format!(
            "arn:aws:s3:::{}-{}/{}/{}",
            kebab(rng, 2),
            rng.range(1000, 9999),
            snake(rng, 2),
            rng.hex(12)
        ),
        _ => {
            format!("projects/{}/locations/us-central1/instances/{}", kebab(rng, 2), kebab(rng, 2))
        }
    }
}

fn tooling_line(rng: &mut Rng, index: usize) -> String {
    match index {
        24 => format!(
            "https://example.com/{}/{}/{}?x={}&y={}#frag",
            rng.pick(WORDS),
            rng.pick(WORDS),
            rng.text(super::ALNUM, 11),
            rng.range(1, 99),
            rng.range(1, 99)
        ),
        25 => format!(
            "github.com/{}/{} v0.0.0-2024{:02}{:02}{:02}{:02}{:02}-{}",
            rng.pick(WORDS),
            kebab(rng, 1),
            rng.range(1, 12),
            rng.range(1, 28),
            rng.range(0, 23),
            rng.range(0, 59),
            rng.range(0, 59),
            rng.hex(12)
        ),
        26 => format!(
            "ETag: \"{}\" Content-Length: {} X-Request-Id: {}",
            rng.hex(32),
            rng.range(1, 99999),
            rng.uuid()
        ),
        27 => format!(
            "io.kubernetes.client.openapi.models.V1{}{}Projection {}",
            camel(rng, 2),
            camel(rng, 2),
            sentence(rng)
        ),
        28 => format!(
            "{}_{}_{}_total{{device=\"eth0\",instance=\"{}:9100\"}} {}",
            rng.pick(&["node", "container", "kube"]),
            snake(rng, 3),
            snake(rng, 1),
            ip(rng),
            rng.range(1, 99999)
        ),
        29 => format!(
            "{} {} failed: connect: connection refused (attempt {} of {})",
            timestamp(rng),
            kebab(rng, 2),
            rng.range(1, 5),
            rng.range(5, 10)
        ),
        30 => format!(
            "dev-disk-by\\x2duuid-{}.device: Job dev-disk-by\\x2duuid-{}.device/start timed out.",
            rng.uuid().replace('-', "\\x2d"),
            rng.uuid().replace('-', "\\x2d")
        ),
        31 => format!(
            "build {} -> {} ({}) artifact {}-{}.{}.{}.tar.gz sha256={}",
            snake(rng, 2),
            kebab(rng, 2),
            rng.pick(WORDS),
            kebab(rng, 1),
            rng.range(0, 9),
            rng.range(0, 30),
            rng.range(0, 99),
            rng.hex(64)
        ),
        32 => format!(
            "{} {} dropped {} events in the last {} seconds (queue {})",
            timestamp(rng),
            snake(rng, 2),
            rng.range(1, 9999),
            rng.range(1, 600),
            kebab(rng, 2)
        ),
        _ => format!("{} {} {}", timestamp(rng), snake(rng, 3), sentence(rng)),
    }
}

pub fn line(rng: &mut Rng) -> String {
    let index = rng.below(34);
    match index {
        0..=11 => system_line(rng, index),
        12..=23 => service_line(rng, index),
        _ => tooling_line(rng, index),
    }
}

pub fn generate(seed: u64, count: usize) -> Vec<String> {
    let mut rng = Rng::new(seed);
    (0..count).map(|_| line(&mut rng)).collect()
}

pub fn hard_line(rng: &mut Rng) -> String {
    match rng.below(12) {
        0 => format!(
            "nvme0n1p{}: {} blocks, sda{} eth{} ens{} cpu{}",
            rng.range(1, 9),
            rng.range(1000, 999_999),
            rng.range(1, 9),
            rng.range(0, 3),
            rng.range(3, 9),
            rng.range(0, 63)
        ),
        1 => format!(
            "/tmp/go-build{}/b001/exe/{}",
            rng.range(100_000_000, 999_999_999),
            kebab(rng, 1)
        ),
        2 => format!(
            "numpy-1.{}.{}-cp312-cp312-manylinux_2_17_x86_64.manylinux2014_x86_64.whl",
            rng.range(20, 29),
            rng.range(0, 9)
        ),
        3 => format!(
            "   Compiling {}-{}.{}.{} (/home/build/.cargo/registry/src/index.crates.io-{}/{}-{}.{}.{})",
            rng.pick(WORDS),
            rng.range(0, 3),
            rng.range(0, 30),
            rng.range(0, 9),
            rng.hex(16),
            rng.pick(WORDS),
            rng.range(0, 3),
            rng.range(0, 30),
            rng.range(0, 9)
        ),
        4 => format!(
            "-Wl,--no-as-needed,-l{} -DCMAKE_BUILD_TYPE=Release -DENABLE_{}=ON",
            rng.pick(WORDS),
            snake(rng, 2).to_uppercase()
        ),
        5 => format!(
            "systemd-cryptsetup@luks\\x2d{}.service: Deactivated successfully.",
            rng.uuid().replace('-', "\\x2d")
        ),
        6 => format!("Root=1-{}-{} Parent={} Sampled=1", rng.hex(8), rng.hex(24), rng.hex(16)),
        7 => format!(
            "quirky_{} stoic_{} {}-{}",
            rng.pick(WORDS),
            rng.pick(WORDS),
            kebab(rng, 3),
            rng.range(1, 9)
        ),
        8 => format!(
            "ip-10-{}-{}-{}.us-west-2.compute.internal kubelet[{}]: {}",
            rng.range(0, 255),
            rng.range(0, 255),
            rng.range(1, 254),
            rng.range(100, 9999),
            sentence(rng)
        ),
        9 => format!(
            "{} {} request_id={} user_id={} session={}",
            timestamp(rng),
            snake(rng, 2),
            rng.text(super::ALNUM, 22),
            rng.range(1, 999_999),
            rng.text("0123456789ABCDEFGHJKMNPQRSTVWXYZ", 26)
        ),
        10 => format!(
            "job {} in namespace {} started by cronjob/{} at {}",
            pod(rng),
            kebab(rng, 1),
            kebab(rng, 3),
            timestamp(rng)
        ),
        _ => format!(
            "{}.{}.{}.{} -> {}:{} state={} rtt={}us cwnd={} retrans={}",
            rng.range(10, 223),
            rng.range(0, 255),
            rng.range(0, 255),
            rng.range(1, 254),
            ip(rng),
            rng.range(1024, 65535),
            rng.pick(&["ESTABLISHED", "TIME_WAIT", "CLOSE_WAIT"]),
            rng.range(10, 9999),
            rng.range(1, 99),
            rng.range(0, 9)
        ),
    }
}

pub fn generate_hard(seed: u64, count: usize) -> Vec<String> {
    let mut rng = Rng::new(seed);
    (0..count).map(|_| hard_line(&mut rng)).collect()
}
