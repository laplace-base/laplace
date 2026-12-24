use super::*;
use crate::lapp::access::{BackPermission, FrontPermission};

#[test]
fn serialize_query() {
    let json = serde_json::to_string(&UpdateQuery::new("test")).unwrap();
    assert_eq!(json, r#"{"lapp_name":"test"}"#);

    let json = serde_json::to_string(&UpdateQuery::new("test").enabled(true)).unwrap();
    assert_eq!(json, r#"{"lapp_name":"test","enabled":true}"#);

    let query = UpdateQuery::new("test")
        .enabled(true)
        .autoload(true)
        .allow_permission(FrontPermission::InvokeBack)
        .deny_permission(BackPermission::Tcp);
    let json = serde_json::to_string(&query).unwrap();
    assert_eq!(
        json,
        r#"{"lapp_name":"test","enabled":true,"autoload":true,"allow_permission":{"front":"invoke_back"},"deny_permission":{"back":"tcp"}}"#
    );
}

#[test]
fn deserialize_query() {
    let query: UpdateQuery = serde_json::from_str(r#"{"lapp_name":"test"}"#).unwrap();
    assert_eq!(query, UpdateQuery::new("test"));
    assert!(!query.is_applied());

    let query: UpdateQuery =
        serde_json::from_str(r#"{"lapp_name":"test","autoload":false,"allow_permission":{"back":"http"}}"#).unwrap();
    assert_eq!(
        query,
        UpdateQuery::new("test")
            .autoload(false)
            .allow_permission(BackPermission::Http)
    );
    assert!(query.is_applied());
}

mod host_tests {
    use super::*;
    use crate::lapp::access::{BackPermission, FrontPermission};
    use crate::lapp::{
        BackHttpSettings, FrontHttpSettings, HostTarget, HttpHosts, HttpMethod, HttpMethods, LappManifestSettings,
        LappUserSettings,
    };

    fn manifest(back: HttpHosts, user_hosts: bool, front: HttpHosts) -> LappManifestSettings {
        let mut manifest = LappManifestSettings::default();
        manifest.required.permissions.front = vec![FrontPermission::Http];
        manifest.required.permissions.back = vec![BackPermission::Http];
        manifest.required.network.http.back = BackHttpSettings {
            hosts: back,
            user_hosts,
            ..BackHttpSettings::new()
        };
        manifest.required.network.http.front = FrontHttpSettings {
            hosts: front,
            ..FrontHttpSettings::new()
        };
        manifest
    }

    fn list(hosts: &[&str]) -> HttpHosts {
        HttpHosts::List(hosts.iter().map(|&host| host.into()).collect())
    }

    fn net(network: &str) -> HttpHostEntry {
        HttpHostEntry {
            target: HostTarget::Network {
                network: network.parse().unwrap(),
                ports: None,
            },
            methods: None,
        }
    }

    /// The applied part of `query`; a refused one changes nothing.
    fn apply(user: &mut LappUserSettings, manifest: &LappManifestSettings, query: UpdateQuery) -> UpdateQuery {
        let before = serde_json::to_string(user).unwrap();
        user.apply(query.clone(), manifest).unwrap_or_else(|_| {
            assert_eq!(serde_json::to_string(user).unwrap(), before, "{query:?}");
            UpdateQuery::new(query.lapp_name)
        })
    }

    fn is_refused(user: &mut LappUserSettings, manifest: &LappManifestSettings, query: UpdateQuery) -> bool {
        user.clone().apply(query, manifest).is_err()
    }

    #[test]
    fn hosts_of_the_manifest_are_allowed_and_denied() {
        let manifest = manifest(list(&["api.org"]), false, list(&["cdn.org"]));
        let mut user = LappUserSettings::new(&manifest);

        let query = UpdateQuery::new("t").allow_http_host(LappSide::Back, Some("API.org".into()));
        assert_eq!(apply(&mut user, &manifest, query.clone()), query);
        assert_eq!(user.allowed.network.http.back.hosts, list(&["API.org"]));
        // The same once more changes nothing.
        assert!(!apply(&mut user, &manifest, query).is_applied());

        // Not in the manifest, and no `user_hosts`.
        let other = UpdateQuery::new("t").allow_http_host(LappSide::Back, Some("other.org".into()));
        assert!(is_refused(&mut user, &manifest, other.clone()));
        assert!(!apply(&mut user, &manifest, other).is_applied());
        // "all" is not asked for.
        let all = UpdateQuery::new("t").allow_http_host(LappSide::Back, None);
        assert!(is_refused(&mut user, &manifest, all));
        // Not a host at all, whatever the manifest.
        let open = self::manifest(HttpHosts::All, false, HttpHosts::All);
        for (side, host) in [
            (LappSide::Back, "a b"),
            (LappSide::Front, "x.org; script-src *"),
            (LappSide::Back, ""),
        ] {
            let query = UpdateQuery::new("t").allow_http_host(side, Some(host.into()));
            assert!(is_refused(&mut user, &open, query), "{host}");
        }

        let deny = UpdateQuery::new("t").deny_http_host(LappSide::Back, Some("api.org".into()));
        assert!(apply(&mut user, &manifest, deny.clone()).is_applied());
        assert!(user.allowed.network.http.back.hosts.is_empty());
        assert!(!apply(&mut user, &manifest, deny).is_applied());
    }

    #[test]
    fn methods_are_narrowed_by_replacing_the_entry() {
        let manifest = manifest(list(&["api.org"]), false, HttpHosts::new());
        let mut user = LappUserSettings::new(&manifest);
        let narrowed = HttpHostEntry {
            methods: Some(HttpMethods::List(vec![HttpMethod::Get])),
            ..HttpHostEntry::from("api.org")
        };

        for entry in [HttpHostEntry::from("api.org"), narrowed.clone()] {
            let query = UpdateQuery::new("t").allow_http_host(LappSide::Back, Some(entry));
            assert!(apply(&mut user, &manifest, query).is_applied());
        }
        assert_eq!(user.allowed.network.http.back.hosts, HttpHosts::List(vec![narrowed]));
    }

    #[test]
    fn user_hosts_and_networks() {
        let manifest = manifest(HttpHosts::List(vec![net("lan")]), false, HttpHosts::new());
        let mut user = LappUserSettings::new(&manifest);

        let inside = UpdateQuery::new("t").allow_http_host(LappSide::Back, Some(net("192.168.1.0/24")));
        assert!(apply(&mut user, &manifest, inside).is_applied());
        let outside = UpdateQuery::new("t").allow_http_host(LappSide::Back, Some(net("127.0.0.0/8")));
        assert!(is_refused(&mut user, &manifest, outside.clone()));

        let open = self::manifest(HttpHosts::List(vec![net("lan")]), true, HttpHosts::new());
        assert!(apply(&mut user, &open, outside).is_applied());
    }

    #[test]
    fn all_of_the_manifest() {
        let manifest = manifest(HttpHosts::All, false, HttpHosts::new());
        let mut user = LappUserSettings::new(&manifest);

        let any = UpdateQuery::new("t").allow_http_host(LappSide::Back, Some("any.org".into()));
        assert!(apply(&mut user, &manifest, any).is_applied());
        let all = UpdateQuery::new("t").allow_http_host(LappSide::Back, None);
        assert!(apply(&mut user, &manifest, all).is_applied());
        assert_eq!(user.allowed.network.http.back.hosts, HttpHosts::All);

        let deny_all = UpdateQuery::new("t").deny_http_host(LappSide::Back, None);
        assert!(apply(&mut user, &manifest, deny_all).is_applied());
        assert!(user.allowed.network.http.back.hosts.is_empty());
    }

    #[test]
    fn front_entries_are_hosts_without_methods() {
        let manifest = manifest(HttpHosts::new(), false, HttpHosts::All);
        let mut user = LappUserSettings::new(&manifest);
        let with_methods = HttpHostEntry {
            methods: Some(HttpMethods::All),
            ..HttpHostEntry::from("cdn.org")
        };

        for entry in [with_methods, net("lan")] {
            let query = UpdateQuery::new("t").allow_http_host(LappSide::Front, Some(entry));
            assert!(is_refused(&mut user, &manifest, query));
        }
        let host = UpdateQuery::new("t").allow_http_host(LappSide::Front, Some("cdn.org".into()));
        assert!(apply(&mut user, &manifest, host.clone()).is_applied());
        assert!(host.changes_hosts_of(LappSide::Front) && !host.changes_hosts_of(LappSide::Back));
    }

    #[test]
    fn all_with_user_hosts_is_any_host() {
        let manifest = manifest(list(&["api.org"]), true, HttpHosts::new());
        let mut user = LappUserSettings::new(&manifest);

        let all = UpdateQuery::new("t").allow_http_host(LappSide::Back, None);
        assert!(apply(&mut user, &manifest, all).is_applied());
        assert_eq!(user.allowed.network.http.back.hosts, HttpHosts::All);

        // Any host has every entry, and one of them is not denied of it.
        let one = UpdateQuery::new("t").allow_http_host(LappSide::Back, Some("other.org".into()));
        assert!(!apply(&mut user, &manifest, one).is_applied());
        let deny = UpdateQuery::new("t").deny_http_host(LappSide::Back, Some("api.org".into()));
        assert!(is_refused(&mut user, &manifest, deny));
        assert_eq!(user.allowed.network.http.back.hosts, HttpHosts::All);
    }

    #[test]
    fn unchanged_all_of_the_manifest_entries_stays_all() {
        let manifest = manifest(list(&["api.org", "cdn.org"]), false, HttpHosts::new());
        let mut user = LappUserSettings::new(&manifest);
        user.allowed.network.http.back.hosts = HttpHosts::All;

        for query in [
            UpdateQuery::new("t").allow_http_host(LappSide::Back, Some("api.org".into())),
            UpdateQuery::new("t").deny_http_host(LappSide::Back, Some("other.org".into())),
        ] {
            assert!(!apply(&mut user, &manifest, query).is_applied());
            assert_eq!(user.allowed.network.http.back.hosts, HttpHosts::All);
        }

        let deny = UpdateQuery::new("t").deny_http_host(LappSide::Back, Some("api.org".into()));
        assert!(apply(&mut user, &manifest, deny).is_applied());
        assert_eq!(user.allowed.network.http.back.hosts, list(&["cdn.org"]));
    }
}

#[cfg(test)]
mod decision_tests {
    use std::path::Path;

    use super::*;
    use crate::lapp::access::{BackPermission, FrontPermission};
    use crate::lapp::{
        BackHttpSettings, HostTarget, HttpHosts, HttpMethod, HttpMethods, LappManifestSettings, LappRequestsSettings,
        LappUserSettings,
    };

    fn rule(methods: &[HttpMethod], request: &str) -> LappRequestRule {
        LappRequestRule {
            methods: if methods.is_empty() {
                HttpMethods::All
            } else {
                HttpMethods::List(methods.to_vec())
            },
            request: request.into(),
        }
    }

    /// A lapp that asks for the requests `GET, POST /api/*` and `GET /status` to `todo`.
    fn caller() -> LappManifestSettings {
        let mut manifest = LappManifestSettings::default();
        manifest.application.title = "Caller".into();
        manifest.application.description = Some("Calls".into());
        manifest.application.tags = Some(vec!["a".into()]);
        manifest.required.permissions.front = vec![FrontPermission::LappsOutgoing];
        manifest.required.lapp_requests = vec![LappRequestsSettings {
            lapp_name: "todo".into(),
            outgoing: Some(vec![
                rule(&[HttpMethod::Get, HttpMethod::Post], "/api/*"),
                rule(&[HttpMethod::Get], "/status"),
            ]),
            ..Default::default()
        }];
        manifest
    }

    fn network(network: &str, ports: Option<&[u16]>, methods: Option<&[HttpMethod]>) -> HttpHostEntry {
        HttpHostEntry {
            target: HostTarget::Network {
                network: network.parse().unwrap(),
                ports: ports.map(<[u16]>::to_vec),
            },
            methods: methods.map(|methods| HttpMethods::List(methods.to_vec())),
        }
    }

    /// A lapp whose backend asks for the hosts `back`, with the methods `GET` and `POST`.
    fn networked(back: Vec<HttpHostEntry>) -> LappManifestSettings {
        let mut manifest = LappManifestSettings::default();
        manifest.required.permissions.back = vec![BackPermission::Http];
        manifest.required.network.http.back = BackHttpSettings {
            hosts: HttpHosts::List(back),
            methods: HttpMethods::List(vec![HttpMethod::Get, HttpMethod::Post]),
            ..BackHttpSettings::new()
        };
        manifest
    }

    fn back_hosts(user: &LappUserSettings) -> Vec<HttpHostEntry> {
        match &user.allowed.network.http.back.hosts {
            HttpHosts::List(entries) => entries.clone(),
            HttpHosts::All => panic!("any host"),
        }
    }

    #[test]
    fn title_and_description_are_set_and_given_back_to_the_manifest() {
        let manifest = caller();
        let mut user = LappUserSettings::new(&manifest);

        let set = UpdateQuery::new("t").title("  Mine ").description("My calls");
        let applied = user.apply(set, &manifest).unwrap();
        assert_eq!(applied, UpdateQuery::new("t").title("Mine").description("My calls"));
        assert_eq!(user.application.title.as_deref(), Some("Mine"));
        assert_eq!(user.application.description.as_deref(), Some("My calls"));

        // The same once more changes nothing; an empty text is the one of the manifest.
        let same = UpdateQuery::new("t").title("Mine").description("My calls");
        assert!(!user.apply(same, &manifest).unwrap().is_applied());
        let unset = user.apply(UpdateQuery::new("t").title(" ").description(""), &manifest);
        assert_eq!(unset.unwrap(), UpdateQuery::new("t").title("").description(""));
        assert_eq!((&user.application.title, &user.application.description), (&None, &None));
        assert!(
            !user
                .apply(UpdateQuery::new("t").title(""), &manifest)
                .unwrap()
                .is_applied()
        );
    }

    #[test]
    fn tags_are_of_the_user_none_or_of_the_manifest() {
        let manifest = caller();
        let mut user = LappUserSettings::new(&manifest);
        let tags = |tags: &[&str]| Some(tags.iter().map(|tag| tag.to_string()).collect::<Vec<_>>());

        let set = UpdateQuery::new("t").tags(tags(&[" b ", "", "c", "b"]));
        assert_eq!(
            user.apply(set, &manifest).unwrap(),
            UpdateQuery::new("t").tags(tags(&["b", "c"]))
        );
        assert_eq!(user.application.tags, tags(&["b", "c"]));
        assert!(
            !user
                .apply(UpdateQuery::new("t").tags(tags(&["b", "c"])), &manifest)
                .unwrap()
                .is_applied()
        );

        // No tags is a decision, and not the same as the tags of the manifest.
        assert!(
            user.apply(UpdateQuery::new("t").tags(tags(&[])), &manifest)
                .unwrap()
                .is_applied()
        );
        assert_eq!(user.application.tags, Some(Vec::new()));
        let default = UpdateQuery::new("t").tags(None);
        assert_eq!(user.apply(default.clone(), &manifest).unwrap(), default);
        assert_eq!(user.application.tags, None);
        assert!(!user.apply(default, &manifest).unwrap().is_applied());

        let json = serde_json::to_string(&UpdateQuery::new("t").tags(None)).unwrap();
        assert_eq!(json, r#"{"lapp_name":"t","tags":"default"}"#);
        let json = serde_json::to_string(&UpdateQuery::new("t").tags(tags(&[]))).unwrap();
        assert_eq!(json, r#"{"lapp_name":"t","tags":{"set":[]}}"#);
    }

    #[test]
    fn data_directory_changes_with_or_without_the_version() {
        let manifest = caller();
        let mut user = LappUserSettings::new(&manifest);
        user.state.last_run_version = Some("0.1.0".into());

        // Without the reset the version stays.
        let own = UpdateQuery::new("t").data_dir(Some("/home/user/data".into()));
        assert_eq!(user.apply(own.clone(), &manifest).unwrap(), own);
        assert_eq!(user.application.data_dir.as_deref(), Some(Path::new("/home/user/data")));
        assert_eq!(user.state.last_run_version.as_deref(), Some("0.1.0"));
        assert!(!user.apply(own.clone(), &manifest).unwrap().is_applied());

        // The reset goes with a change only: the same directory keeps the version.
        let same = own.reset_last_run_version(true);
        assert!(!user.apply(same, &manifest).unwrap().is_applied());
        assert_eq!(user.state.last_run_version.as_deref(), Some("0.1.0"));
        let alone = UpdateQuery::new("t").reset_last_run_version(true);
        assert!(user.apply(alone, &manifest).is_err());

        let default = UpdateQuery::new("t").data_dir(None).reset_last_run_version(true);
        assert_eq!(user.apply(default, &manifest).unwrap(), UpdateQuery {
            reset_last_run_version: true,
            ..UpdateQuery::new("t").data_dir(None)
        });
        assert_eq!(
            (&user.application.data_dir, &user.state.last_run_version),
            (&None, &None)
        );

        // Nothing to reset: only the directory is told as changed.
        let again = UpdateQuery::new("t")
            .data_dir(Some("sub".into()))
            .reset_last_run_version(true);
        assert_eq!(
            user.apply(again, &manifest).unwrap(),
            UpdateQuery::new("t").data_dir(Some("sub".into()))
        );

        let empty = UpdateQuery::new("t").data_dir(Some("".into()));
        assert!(user.apply(empty, &manifest).is_err());
    }

    #[test]
    fn methods_ports_and_networks_are_narrowed_by_replacing_the_entry() {
        let lan = network("lan", Some(&[80, 8080]), None);
        let manifest = networked(vec![lan.clone(), "api.org".into()]);
        let mut user = LappUserSettings::new(&manifest);
        let allow = |entry: HttpHostEntry| UpdateQuery::new("t").allow_http_host(LappSide::Back, Some(entry));
        let replace = |old: &HttpHostEntry, new: HttpHostEntry| {
            UpdateQuery::new("t").replace_http_host(LappSide::Back, old.clone(), new)
        };

        assert!(user.apply(allow(lan.clone()), &manifest).unwrap().is_applied());

        // The methods: the entry of the same network and ports is replaced.
        let get = network("lan", Some(&[80, 8080]), Some(&[HttpMethod::Get]));
        assert!(user.apply(allow(get.clone()), &manifest).unwrap().is_applied());
        assert_eq!(back_hosts(&user), vec![get.clone()]);

        // Other ports are another entry: it takes the place of the one it is chosen from.
        let port = network("lan", Some(&[80]), Some(&[HttpMethod::Get]));
        assert!(user.apply(replace(&get, port.clone()), &manifest).unwrap().is_applied());
        assert_eq!(back_hosts(&user), vec![port.clone()]);

        // And so is another network, inside the one of the manifest.
        let subnet = network("192.168.1.0/24", Some(&[80]), Some(&[HttpMethod::Get]));
        assert!(
            user.apply(replace(&port, subnet.clone()), &manifest)
                .unwrap()
                .is_applied()
        );
        assert_eq!(back_hosts(&user), vec![subnet.clone()]);

        // A replacement that is refused leaves the entry as it is: a port, a network or a host the
        // manifest does not ask for, no ports and no methods at all.
        for refused in [
            network("192.168.1.0/24", Some(&[22]), None),
            network("127.0.0.0/8", Some(&[80]), None),
            network("192.168.1.0/24", Some(&[]), None),
            network("192.168.1.0/24", Some(&[80]), Some(&[])),
            "other.org".into(),
        ] {
            assert!(
                user.apply(replace(&subnet, refused.clone()), &manifest).is_err(),
                "{refused:?}"
            );
            assert_eq!(back_hosts(&user), vec![subnet.clone()], "{refused:?}");
        }

        // Several choices of one entry of the manifest stay next to each other.
        let other = network("10.0.0.0/8", None, None);
        assert!(user.apply(allow(other.clone()), &manifest).unwrap().is_applied());
        assert_eq!(back_hosts(&user), [subnet.clone(), other.clone()]);
        // One that takes the place of another does not stay twice.
        assert!(
            user.apply(replace(&subnet, other.clone()), &manifest)
                .unwrap()
                .is_applied()
        );
        assert_eq!(back_hosts(&user), vec![other.clone()]);

        // What replaces nothing that is allowed is just allowed.
        assert!(
            user.apply(replace(&subnet, "api.org".into()), &manifest)
                .unwrap()
                .is_applied()
        );
        assert_eq!(back_hosts(&user), [other, "api.org".into()]);
        assert!(user.allowed.validate().is_ok());
    }

    #[test]
    fn outgoing_rules_are_those_of_the_manifest() {
        use RequestDirection::Outgoing;

        let manifest = caller();
        let mut user = LappUserSettings::new(&manifest);
        user.allow_front(FrontPermission::LappsOutgoing);
        let api = rule(&[HttpMethod::Get, HttpMethod::Post], "/api/*");

        let allow = UpdateQuery::new("t").allow_lapp_request(Outgoing, "todo", api.clone());
        assert_eq!(user.apply(allow.clone(), &manifest).unwrap(), allow);
        assert_eq!(
            user.outgoing_target(&manifest, "todo", "POST", "/api/add"),
            Some("todo")
        );
        assert!(!user.apply(allow, &manifest).unwrap().is_applied());

        // Not what the manifest asks for: another lapp, other methods, another path, no methods.
        for (lapp_name, refused) in [
            ("echo", api.clone()),
            ("todo", rule(&[], "/api/*")),
            ("todo", rule(&[HttpMethod::Get], "/api/*")),
            ("todo", rule(&[HttpMethod::Get], "/other")),
            ("todo", rule(&[HttpMethod::Get], "status")),
        ] {
            let query = UpdateQuery::new("t").allow_lapp_request(Outgoing, lapp_name, refused.clone());
            assert!(user.apply(query, &manifest).is_err(), "{lapp_name} {refused:?}");
        }

        let deny = UpdateQuery::new("t").deny_lapp_request(Outgoing, "todo", api.clone());
        assert_eq!(user.apply(deny.clone(), &manifest).unwrap(), deny);
        assert!(user.allowed.lapp_requests.is_empty());
        assert!(user.outgoing_target(&manifest, "todo", "POST", "/api/add").is_none());
        assert!(!user.apply(deny, &manifest).unwrap().is_applied());

        // A wider rule written by hand lets the requests of the manifest rule through, and goes
        // with it.
        user.allowed.lapp_requests = vec![LappRequestsSettings {
            lapp_name: "todo".into(),
            outgoing: Some(vec![rule(&[], "/*")]),
            ..Default::default()
        }];
        let deny = UpdateQuery::new("t").deny_lapp_request(Outgoing, "todo", api);
        assert!(user.apply(deny, &manifest).unwrap().is_applied());
        assert!(user.allowed.lapp_requests.is_empty());
    }

    #[test]
    fn incoming_rules_are_of_the_user() {
        use RequestDirection::Incoming;

        let manifest = LappManifestSettings::default();
        let mut user = LappUserSettings::new(&manifest);
        user.allow_back(BackPermission::LappsIncoming);
        let list = rule(&[HttpMethod::Get], "/api/list");

        let allow = UpdateQuery::new("t").allow_lapp_request(Incoming, "todomvc", list.clone());
        assert_eq!(user.apply(allow.clone(), &manifest).unwrap(), allow);
        assert!(user.allows_incoming(&manifest, "todomvc", "GET", "/api/list"));
        assert!(!user.apply(allow, &manifest).unwrap().is_applied());

        for (caller, refused) in [
            ("Todo MVC", list.clone()),
            ("todomvc", rule(&[HttpMethod::Get], "api")),
            ("todomvc", rule(&[HttpMethod::Get], "/a*/b")),
            ("todomvc", LappRequestRule {
                methods: HttpMethods::List(Vec::new()),
                request: "/api".into(),
            }),
        ] {
            let query = UpdateQuery::new("t").allow_lapp_request(Incoming, caller, refused.clone());
            assert!(user.apply(query, &manifest).is_err(), "{caller} {refused:?}");
        }

        // Only the rule itself is denied, not what it would let through.
        let wide = rule(&[], "/api/*");
        let allow_wide = UpdateQuery::new("t").allow_lapp_request(Incoming, "todomvc", wide.clone());
        assert!(user.apply(allow_wide, &manifest).unwrap().is_applied());
        let deny = UpdateQuery::new("t").deny_lapp_request(Incoming, "todomvc", list);
        assert!(user.apply(deny.clone(), &manifest).unwrap().is_applied());
        assert!(user.allows_incoming(&manifest, "todomvc", "POST", "/api/add"));
        assert!(!user.apply(deny, &manifest).unwrap().is_applied());

        let deny_wide = UpdateQuery::new("t").deny_lapp_request(Incoming, "todomvc", wide);
        assert!(user.apply(deny_wide, &manifest).unwrap().is_applied());
        assert!(user.allowed.lapp_requests.is_empty());
    }

    #[test]
    fn target_is_one_for_a_lapp_of_the_manifest_whoever_calls_under_that_name() {
        use RequestDirection::{Incoming, Outgoing};

        let manifest = caller();
        let mut user = LappUserSettings::new(&manifest);
        user.allow_front(FrontPermission::LappsOutgoing);
        user.allow_back(BackPermission::LappsIncoming);
        let api = rule(&[HttpMethod::Get, HttpMethod::Post], "/api/*");
        let status = rule(&[HttpMethod::Get], "/status");
        let apply = |user: &mut LappUserSettings, query: UpdateQuery| {
            let applied = user.apply(query, &manifest).unwrap().is_applied();
            assert_eq!(user.allowed.validate(), Ok(()));
            applied
        };

        // The local lapp `todo` calls this one, and the `todo` of the manifest is another lapp.
        let incoming = UpdateQuery::new("t").allow_lapp_request(Incoming, "todo", rule(&[], "/api/*"));
        assert!(apply(&mut user, incoming));
        let bind = UpdateQuery::new("t").lapp_request_target("todo", Some("todo-2".into()));
        assert!(apply(&mut user, bind.clone()));
        assert!(!apply(&mut user, bind));
        for rule in [&api, &status] {
            let allow = UpdateQuery::new("t").allow_lapp_request(Outgoing, "todo", rule.clone());
            assert!(apply(&mut user, allow));
        }

        assert_eq!(
            user.outgoing_target(&manifest, "todo", "GET", "/status"),
            Some("todo-2")
        );
        assert_eq!(
            user.outgoing_target(&manifest, "todo", "POST", "/api/add"),
            Some("todo-2")
        );
        assert!(user.allows_incoming(&manifest, "todo", "GET", "/api/list"));
        assert!(!user.allows_incoming(&manifest, "todo-2", "GET", "/api/list"));

        // Entries written by hand, apart from each other: the target changes in every one.
        user.allowed.lapp_requests = vec![
            LappRequestsSettings {
                lapp_name: "todo".into(),
                incoming: Some(vec![rule(&[], "/api/*")]),
                ..Default::default()
            },
            LappRequestsSettings {
                lapp_name: "todo".into(),
                target: Some("todo-2".into()),
                outgoing: Some(vec![api.clone()]),
                ..Default::default()
            },
            LappRequestsSettings {
                lapp_name: "todo".into(),
                target: Some("todo-2".into()),
                outgoing: Some(vec![status.clone()]),
                ..Default::default()
            },
        ];
        assert_eq!(user.allowed.validate(), Ok(()));
        let rebind = UpdateQuery::new("t").lapp_request_target("todo", Some("todo-3".into()));
        assert!(apply(&mut user, rebind));
        assert_eq!(
            user.outgoing_target(&manifest, "todo", "GET", "/status"),
            Some("todo-3")
        );
        assert_eq!(
            user.outgoing_target(&manifest, "todo", "GET", "/api/list"),
            Some("todo-3")
        );

        // The lapp of the same name is no target at all; without rules nothing is left of it.
        let unbind = UpdateQuery::new("t").lapp_request_target("todo", Some("todo".into()));
        assert!(apply(&mut user, unbind));
        assert_eq!(user.outgoing_target(&manifest, "todo", "GET", "/status"), Some("todo"));
        for rule in [api, status] {
            let deny = UpdateQuery::new("t").deny_lapp_request(Outgoing, "todo", rule);
            assert!(apply(&mut user, deny));
        }
        assert_eq!(user.allowed.lapp_requests.len(), 1);
        assert!(user.allows_incoming(&manifest, "todo", "GET", "/api/list"));

        // Not a name, and not a lapp the manifest asks for.
        let invalid = UpdateQuery::new("t").lapp_request_target("todo", Some("Todo 2".into()));
        assert!(user.apply(invalid, &manifest).is_err());
        let unasked = UpdateQuery::new("t").lapp_request_target("echo", Some("echo-2".into()));
        assert!(user.apply(unasked, &manifest).is_err());
        // A target alone is kept until the rules come.
        let early = UpdateQuery::new("t").lapp_request_target("todo", Some("todo-2".into()));
        assert!(apply(&mut user, early));
        assert_eq!(user.allowed.lapp_requests.len(), 2);
    }
}
