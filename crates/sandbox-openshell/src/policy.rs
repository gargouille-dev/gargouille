//! What a sandbox may touch and reach. It is always sent whole: without one, the gateway would take
//! the image's own.
//!
//! **The network is open for now**: [`open`] is its only rule. It is the widest OpenShell accepts,
//! which refuses all it is not told of. It leaves out:
//!
//! - names of one or two labels (`pypi.org`) but those given: OpenShell resolves only the names a
//!   rule holds, and refuses `*.org` in one. Three labels or more are all resolved;
//! - ports other than [`PORTS`]: a rule lists its ports, and each new connection takes longer the
//!   more it lists;
//! - the forges a sandbox uses (`forge`), of which only their own rules say what may be done;
//! - UDP, and what no rule can open: the gateway's own loopback, link-local addresses (a cloud's
//!   metadata), the ports of Kubernetes and etcd.

use std::collections::{BTreeSet, HashMap};

use crate::protocol::openshell::sandbox::v1::{
    FilesystemPolicy, LandlockPolicy, NetworkBinary, NetworkEndpoint, NetworkPolicyRule, NetworkTlsMode, SandboxPolicy,
};
use crate::sandbox::WORKDIR;

/// The ports open: SSH, the web, git's, and those development servers and model servers take.
const PORTS: [u32; 12] = [22, 80, 443, 3000, 4000, 5000, 8000, 8080, 8443, 9000, 9418, 11434];

/// Every name of three labels or more.
const NAMES: &str = "**.*.*";

/// Every address but this network's own (`0.0.0.0/8`), the loopback and the link-local ones, which
/// OpenShell refuses a rule for: a range that holds one of them closes the whole rule.
pub(crate) const ADDRESSES: [&str; 29] = [
    "1.0.0.0/8",
    "2.0.0.0/7",
    "4.0.0.0/6",
    "8.0.0.0/5",
    "16.0.0.0/4",
    "32.0.0.0/3",
    "64.0.0.0/3",
    "96.0.0.0/4",
    "112.0.0.0/5",
    "120.0.0.0/6",
    "124.0.0.0/7",
    "126.0.0.0/8",
    "128.0.0.0/3",
    "160.0.0.0/5",
    "168.0.0.0/8",
    "169.0.0.0/9",
    "169.128.0.0/10",
    "169.192.0.0/11",
    "169.224.0.0/12",
    "169.240.0.0/13",
    "169.248.0.0/14",
    "169.252.0.0/15",
    "169.255.0.0/16",
    "170.0.0.0/7",
    "172.0.0.0/6",
    "176.0.0.0/4",
    "192.0.0.0/2",
    "2000::/3",
    "fc00::/7",
];

/// The policy of a sandbox, whose network has these `rules`, each by its name.
pub(crate) fn policy(rules: HashMap<String, NetworkPolicyRule>) -> SandboxPolicy {
    let paths = |paths: &[&str]| paths.iter().map(|&path| path.to_owned()).collect();
    SandboxPolicy {
        version: 1,
        filesystem: Some(FilesystemPolicy {
            include_workdir: true,
            read_only: paths(&[
                "/bin",
                "/etc",
                "/lib",
                "/lib64",
                "/opt",
                "/proc",
                "/sbin",
                "/sys/fs/cgroup",
                "/usr",
                "/var/log",
                "/dev/random",
                "/dev/urandom",
            ]),
            // Memory shared between processes, as browsers and Python's use, is files of `/dev/shm`.
            read_write: paths(&[WORKDIR, "/tmp", "/dev/null", "/dev/shm", "/dev/zero"]),
        }),
        // An image need not have every path above.
        landlock: Some(LandlockPolicy {
            compatibility: "best_effort".to_owned(),
        }),
        network_policies: rules,
        ..SandboxPolicy::default()
    }
}

/// Every address, by any name of three labels or more, and by `names`; but for what the rules of
/// `forges` say of their own hosts.
///
/// OpenShell refuses two rules that match one host and port and don't agree on whether TLS is read
/// on the way. A forge's is, so names of three labels or more have theirs read too on a forge's port:
/// most often 443, where it is the client that speaks first.
pub(crate) fn open(names: &[String], forges: &[NetworkEndpoint]) -> HashMap<String, NetworkPolicyRule> {
    let read: BTreeSet<u32> = forges.iter().flat_map(|forge| forge.ports.clone()).collect();
    let (read, whole): (Vec<u32>, Vec<u32>) = PORTS.iter().partition(|port| read.contains(port));
    let is_forge = |name: &String| forges.iter().any(|forge| forge.host.eq_ignore_ascii_case(name));
    let endpoint = |host: &str, ports: &[u32], tls: NetworkTlsMode| NetworkEndpoint {
        host: host.to_owned(),
        ports: ports.to_vec(),
        allowed_ips: ADDRESSES.map(str::to_owned).to_vec(),
        tls: tls.into(),
        ..NetworkEndpoint::default()
    };
    // As it comes: read by the gateway, a protocol where the server speaks first (SSH) would wait
    // forever.
    let skip = NetworkTlsMode::Skip;
    // No name: the addresses reached as such.
    let mut endpoints = vec![endpoint("", &PORTS, skip), endpoint(NAMES, &whole, skip)];
    if !read.is_empty() {
        endpoints.push(endpoint(NAMES, &read, NetworkTlsMode::Unspecified));
    }
    let others = names.iter().filter(|name| !is_forge(name));
    endpoints.extend(others.map(|name| endpoint(name, &PORTS, skip)));
    let rule = NetworkPolicyRule {
        name: "open".to_owned(),
        endpoints,
        binaries: vec![NetworkBinary { path: "/**".to_owned() }],
    };
    HashMap::from([(rule.name.clone(), rule)])
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use super::*;

    /// The first and the last address of `range`, as numbers.
    fn ends(range: &str) -> (u32, u32) {
        let (first, bits) = range.split_once('/').unwrap();
        let first = first.parse::<Ipv4Addr>().unwrap().to_bits();
        (first, first | (u32::MAX >> bits.parse::<u32>().unwrap()))
    }

    #[test]
    fn every_address_is_open_but_those_openshell_refuses_a_rule_for() {
        let mut ranges: Vec<_> = ADDRESSES
            .into_iter()
            .filter(|range| !range.contains(':'))
            .chain(["0.0.0.0/8", "127.0.0.0/8", "169.254.0.0/16"])
            .map(ends)
            .collect();
        ranges.sort_unstable();
        assert_eq!((ranges[0].0, ranges[ranges.len() - 1].1), (0, u32::MAX));
        for pair in ranges.windows(2) {
            assert_eq!(pair[0].1 + 1, pair[1].0, "no gap, no overlap");
        }
    }

    #[test]
    fn a_short_name_is_open_when_given() {
        let rules = open(&["pypi.org".to_owned()], &[]);
        let hosts: Vec<_> = rules["open"].endpoints.iter().map(|open| open.host.as_str()).collect();
        assert_eq!(hosts, ["", "**.*.*", "pypi.org"]);
    }

    /// Two that match the same host and port are refused by the gateway when they differ on TLS, and
    /// one that names the forge would open it whole.
    #[test]
    fn a_forge_s_host_is_left_to_its_own_rules() {
        let forge = |host: &str, port| NetworkEndpoint {
            host: host.to_owned(),
            ports: vec![port],
            ..NetworkEndpoint::default()
        };
        let forges = [
            forge("github.com", 443),
            forge("git.example.com", 8443),
            forge("git.example.com", 7990),
        ];
        let rules = open(&["GitHub.com".to_owned(), "pypi.org".to_owned()], &forges);
        let opened: Vec<_> = rules["open"]
            .endpoints
            .iter()
            .map(|open| (open.host.as_str(), open.ports.len(), open.tls()))
            .collect();
        let (skip, read) = (NetworkTlsMode::Skip, NetworkTlsMode::Unspecified);
        assert_eq!(
            opened,
            [
                ("", 12, skip),
                (NAMES, 10, skip),
                (NAMES, 2, read),
                ("pypi.org", 12, skip)
            ]
        );
        assert_eq!(rules["open"].endpoints[2].ports, [443, 8443], "no port more is open");
    }
}
