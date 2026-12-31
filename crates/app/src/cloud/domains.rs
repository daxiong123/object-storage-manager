//! 仅允许能够证明整条路径直达原桶的简单配置。
//! 域名聚合结果只作候选。生成与刷新必须在同一账号会话里重新核验。
use super::*;
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DomainInfo {
    pub host: String,
    pub public: bool,
    pub private: bool,
    pub refresh: bool,
    pub note: String,
}
impl DomainInfo {
    fn disabled(host: &str, reason: &str) -> Self {
        Self {
            host: host.into(),
            public: false,
            private: false,
            refresh: false,
            note: reason.into(),
        }
    }
    fn trusted(host: &str, public: bool, private: bool) -> Self {
        let note = if private {
            "已核验七牛私有下载"
        } else if public {
            "已核验回源，请确认允许匿名访问"
        } else {
            "仅可刷新，访问受限或私有下载条件不足"
        };
        Self {
            host: host.into(),
            public,
            private,
            refresh: true,
            note: note.into(),
        }
    }
}
const ROUTE: &str = "无法核验回源路径，请检查路径改写、备用源和配置读取权限";
const DISABLED: &str = "域名未正常上线或未启用 HTTPS";
const INCOMPLETE: &str = "域名配置响应不完整，无法核验路径";
fn nonempty(x: &Value) -> bool {
    match x {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}
fn active(x: &Value) -> bool {
    nonempty(x) && x["Switch"] != "off" && x["enable"] != false && x["enable"] != "off"
}
fn qiniu_config(host: &str, bucket: &str, v: &Value) -> DomainInfo {
    if v["name"] != host
        || v["type"] != "normal"
        || v["operatingState"] != "success"
        || v["protocol"] != "https"
        || nonempty(&v["freezeType"])
        || matches!(
            v["operationType"].as_str(),
            Some("offline" | "offline_domain" | "freeze_domain")
        )
    {
        return DomainInfo::disabled(host, DISABLED);
    }
    let source = &v["source"];
    // 普通域名默认沿用访问域名。即使桶名相同，覆盖回源 Host 也可能改变实际路由。
    let same_host = match &source["sourceHost"] {
        Value::Null => true,
        Value::String(name) => name.is_empty() || name.eq_ignore_ascii_case(host),
        _ => false,
    };
    if source["sourceType"] != "qiniuBucket"
        || source["sourceQiniuBucket"] != bucket
        || !same_host
        || [
            "advancedSources",
            "sourceDomain",
            "sourceIPs",
            "sourcePath",
            "rewrite",
        ]
        .iter()
        .any(|k| nonempty(&source[k]))
        || ["urlRewrite", "rewrite", "sourceRewrite"]
            .iter()
            .any(|k| active(&v[k]))
    {
        return DomainInfo::disabled(host, ROUTE);
    }
    let auth = &v["bsauth"];
    // 七牛用空类型加空列表表示黑白名单关闭，即使仍返回默认配置对象。
    let list_enabled = |key: &str, kind: &str, entries: &str| {
        let rule = &v[key];
        active(rule) && (rule[kind] != "" || nonempty(&rule[entries]))
    };
    let restricted = active(&v["timeACL"])
        || active(&v["uaACL"])
        || list_enabled("ipACL", "ipACLType", "ipACLValues")
        || list_enabled("referer", "refererType", "refererValues");
    let private = !restricted
        && auth["enable"] == true
        && auth["isQiniuPrivate"] == true
        && v["cache"]["ignoreParam"] == false
        && !nonempty(&v["cache"]["ignoreParams"])
        && !nonempty(&auth["userAuthReqConf"])
        && !nonempty(&auth["path"])
        && !nonempty(&auth["userAuthMatchRuleConf"]);
    DomainInfo::trusted(
        host,
        !restricted && !active(auth) && auth["isQiniuPrivate"] != true,
        private,
    )
}
fn ali_config(host: &str, configs: &Value) -> DomainInfo {
    let Some(rules) = configs["DomainConfigs"]["DomainConfig"].as_array() else {
        return DomainInfo::disabled(host, INCOMPLETE);
    };
    let mut public = true;
    for rule in rules {
        if rule["Status"] != "success" {
            return DomainInfo::disabled(host, ROUTE);
        }
        let Some(name) = rule["FunctionName"].as_str() else {
            return DomainInfo::disabled(host, INCOMPLETE);
        };
        match name {
            "aliauth"
            | "remote_auth"
            | "referer_white_list_set"
            | "referer_black_list_set"
            | "ip_black_list_set"
            | "ip_white_list_set"
            | "ua_black_list_set"
            | "ua_white_list_set" => public = false,
            "https_option"
            | "https_force"
            | "http2"
            | "http3"
            | "gzip"
            | "brotli"
            | "filetype_based_ttl_set"
            | "path_based_ttl_set"
            | "set_resp_header"
            | "range"
            | "video_seek"
            | "l2_oss_key"
            | "https_tls_version"
            | "tls_cipher_suite"
            | "hsts"
            | "oss_auth" => {}
            _ => return DomainInfo::disabled(host, ROUTE),
        }
    }
    DomainInfo::trusted(host, public, false)
}
fn tencent_config(host: &str, source: &str, v: &Value) -> DomainInfo {
    if v["Domain"] != host || v["Status"] != "online" || v["Https"]["Switch"] != "on" {
        return DomainInfo::disabled(host, DISABLED);
    }
    let origin = &v["Origin"];
    // 规则引擎可能改写路径。配置存在时只接受明确关闭，不能根据 Content 为空推断关闭。
    let disabled = |feature: &Value| feature.is_null() || feature["Switch"] == "off";
    if origin["OriginType"] != "cos"
        || origin["Origins"] != json!([source])
        || origin["ServerName"] != source
        || !disabled(&v["RuleEngine"])
        || (nonempty(&origin["BasePath"]) && origin["BasePath"] != "/")
        || ["BackupOrigins", "PathRules", "PathBasedOrigin"]
            .iter()
            .any(|k| nonempty(&origin[k]))
        || ["Mainland", "Overseas"]
            .iter()
            .any(|k| nonempty(&v["SpecificConfig"][k]))
        || [
            "UrlRedirect",
            "UrlRewrite",
            "OriginPullUrlRewrite",
            "OriginPullRewrite",
            "Rewrite",
            "FollowRedirect",
            "EdgeFunction",
            "RequestHeader",
        ]
        .iter()
        .any(|k| active(&v[k]))
    {
        return DomainInfo::disabled(host, ROUTE);
    }
    let public = disabled(&v["GeoBlocker"])
        && ![
            "Authentication",
            "AdvancedAuthentication",
            "RemoteAuthentication",
            "IpFilter",
            "Referer",
            "AccessControl",
            "UaFilter",
            "UserAgentFilter",
        ]
        .iter()
        .any(|k| active(&v[k]));
    DomainInfo::trusted(host, public, false)
}

pub(super) async fn verified(
    p: &BuiltProvider,
    bucket: &Bucket,
    host: &str,
) -> Result<DomainInfo, String> {
    if manual_host(host)? != host {
        return Err("请重新选择已核验的域名".into());
    }
    let mut domains = discover(p, bucket, Some(host)).await?;
    if domains.len() != 1 {
        return Err("域名已解绑或归属发生变化，请重新选择分享域名".into());
    }
    let d = domains.remove(0);
    if !d.refresh {
        return Err(d.note);
    }
    Ok(d)
}

pub(super) async fn discover(
    p: &BuiltProvider,
    target: &Bucket,
    only: Option<&str>,
) -> Result<Vec<DomainInfo>, String> {
    let bucket = target.name.as_str();
    if bucket.is_empty() {
        return Err("请先选择空间".into());
    }
    let mut out = Vec::new();
    let matches =
        |host: &str| only.is_none_or(|h| h == host) && manual_host(host).as_deref() == Ok(host);
    let error =
        |e: StorageError| format!("域名或回源配置读取失败，请核对 CDN 域名及配置读取权限。{e}");
    match p {
        BuiltProvider::Qiniu(q) => {
            let mut hosts = q.bound_domains(bucket).await.map_err(error)?;
            hosts.sort();
            hosts.dedup();
            for host in hosts.iter().filter(|h| matches(h)) {
                let d = match q.domain_info(host).await {
                    Ok(config) => qiniu_config(host, bucket, &config),
                    Err(e) => DomainInfo::disabled(host, &error(e)),
                };
                out.push(d);
            }
        }
        BuiltProvider::Aliyun(a) => {
            let region = a
                .sharing_region(bucket, target.region.as_deref())
                .await
                .map_err(error)?;
            let source = format!("{bucket}.{region}.aliyuncs.com");
            let mut seen = HashSet::new();
            for page in 1..=1000 {
                let mut params = vec![("PageNumber", page.to_string()), ("PageSize", "100".into())];
                if let Some(host) = only {
                    params.push(("DomainName", host.into()));
                }
                let data = a
                    .cdn_api("DescribeUserDomains", &params)
                    .await
                    .map_err(error)?;
                let total = data["TotalCount"].as_u64().ok_or(INCOMPLETE)?;
                if total == 0 && seen.is_empty() {
                    break;
                }
                let rows = data["Domains"]["PageData"].as_array().ok_or(INCOMPLETE)?;
                for row in rows {
                    let host = row["DomainName"].as_str().ok_or(INCOMPLETE)?;
                    if !seen.insert(host.to_owned()) {
                        return Err("域名分页重复".into());
                    }
                    if !matches(host) {
                        continue;
                    }
                    let sources = row["Sources"]["Source"].as_array().ok_or(INCOMPLETE)?;
                    if !sources.iter().any(|v| v["Content"] == source) {
                        continue;
                    }
                    let d = if row["SslProtocol"] != "on"
                        || row["DomainStatus"] != "online"
                        || row["Sandbox"] == "true"
                        || row["Sandbox"] == true
                    {
                        DomainInfo::disabled(host, DISABLED)
                    } else if sources.len() != 1 || sources[0]["Type"] != "oss" {
                        DomainInfo::disabled(host, ROUTE)
                    } else {
                        match a
                            .cdn_api(
                                "DescribeCdnDomainConfigs",
                                &[("DomainName", host.to_string())],
                            )
                            .await
                        {
                            Ok(config) => ali_config(host, &config),
                            Err(e) => DomainInfo::disabled(host, &error(e)),
                        }
                    };
                    out.push(d);
                }
                if seen.len() as u64 == total {
                    break;
                }
                if page == 1000 || rows.is_empty() || seen.len() as u64 > total {
                    return Err(INCOMPLETE.into());
                }
            }
        }
        BuiltProvider::Tencent(t) => {
            let region = t
                .sharing_region(bucket, target.region.as_deref())
                .await
                .map_err(error)?;
            let source = format!("{bucket}.cos.{region}.myqcloud.com");
            let mut seen = HashSet::new();
            for page in 1..=1000 {
                let mut params = json!({"Offset":seen.len(),"Limit":20});
                if let Some(host) = only {
                    params["Filters"] = json!([{"Name":"domain","Value":[host]}]);
                }
                let data = t
                    .cdn_api("DescribeDomainsConfig", params)
                    .await
                    .map_err(error)?;
                let total = data["TotalNumber"].as_u64().ok_or(INCOMPLETE)?;
                if total == 0 && seen.is_empty() {
                    break;
                }
                let rows = data["Domains"].as_array().ok_or(INCOMPLETE)?;
                for row in rows {
                    let host = row["Domain"].as_str().ok_or(INCOMPLETE)?;
                    if !seen.insert(host.to_owned()) {
                        return Err("域名分页重复".into());
                    }
                    if matches(host)
                        && row["Origin"]["Origins"]
                            .as_array()
                            .is_some_and(|list| list.iter().any(|v| v == &source))
                    {
                        out.push(tencent_config(host, &source, row));
                    }
                }
                if seen.len() as u64 == total {
                    break;
                }
                if page == 1000 || rows.is_empty() || seen.len() as u64 > total {
                    return Err(INCOMPLETE.into());
                }
            }
        }
    }
    out.sort_by(|a, b| a.host.cmp(&b.host));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn private_download_requires_native_auth_and_query_preservation() {
        let host = "img.example.org";
        let mut cfg = json!({"name":host,"type":"normal","protocol":"https","operatingState":"success","source":{"sourceType":"qiniuBucket","sourceQiniuBucket":"b"},"cache":{"ignoreParam":false},"bsauth":{"isQiniuPrivate":true,"enable":true}});
        let d = qiniu_config(host, "b", &cfg);
        assert!(d.private && !d.public && d.refresh);
        assert!(!qiniu_config(host, "other", &cfg).refresh);
        cfg["ipACL"] = json!({"ipACLType":"","ipACLValues":[]});
        cfg["referer"] = json!({"refererType":"","refererValues":[]});
        assert!(qiniu_config(host, "b", &cfg).private);
        cfg["referer"]["refererType"] = json!("white");
        assert!(!qiniu_config(host, "b", &cfg).private);
        cfg["referer"] = Value::Null;
        cfg["operationType"] = json!("offline_domain");
        assert!(!qiniu_config(host, "b", &cfg).refresh);
        cfg["operationType"] = json!("online_domain");
        cfg["cache"]["ignoreParam"] = json!(true);
        assert!(!qiniu_config(host, "b", &cfg).private);
        cfg["bsauth"]["isQiniuPrivate"] = json!(false);
        assert!(!qiniu_config(host, "b", &cfg).public);
    }
    #[test]
    fn qiniu_origin_host_must_match_the_bound_domain() {
        let host = "img.example.org";
        let mut cfg = json!({
            "name":host, "type":"normal", "protocol":"https", "operatingState":"success",
            "source":{"sourceType":"qiniuBucket","sourceQiniuBucket":"b"},
            "cache":{"ignoreParam":false}, "bsauth":{"isQiniuPrivate":true,"enable":true}
        });
        for host_override in [Value::Null, json!(""), json!("IMG.EXAMPLE.ORG")] {
            cfg["source"]["sourceHost"] = host_override;
            let domain = qiniu_config(host, "b", &cfg);
            assert!(domain.private && domain.refresh);
        }
        for host_override in [
            json!("another.example.org"),
            json!("img.example.org:8080"),
            json!(false),
        ] {
            cfg["source"]["sourceHost"] = host_override;
            for auth in [json!({"isQiniuPrivate":true,"enable":true}), Value::Null] {
                cfg["bsauth"] = auth;
                assert_eq!(
                    qiniu_config(host, "b", &cfg),
                    DomainInfo::disabled(host, ROUTE)
                );
            }
        }
    }

    fn tencent_with_features(engine: Value, geo: Value) -> DomainInfo {
        let host = "img.example.org";
        let source = "a-123.cos.ap-beijing.myqcloud.com";
        let cfg = json!({
            "Domain":host,"Status":"online","Https":{"Switch":"on"},
            "Origin":{"OriginType":"cos","Origins":[source],"ServerName":source},
            "RuleEngine":engine,"GeoBlocker":geo
        });
        tencent_config(host, source, &cfg)
    }

    #[test]
    fn tencent_rule_engine_requires_proof_that_rules_are_disabled() {
        for engine in [
            json!({"Switch":"on","Content":"[{}]"}),
            json!({"Switch":"on","Content":"[]"}),
            json!({"Switch":"on"}),
            json!({"Content":"[{}]"}),
            json!({"Switch":"unknown"}),
        ] {
            let domain = tencent_with_features(engine, Value::Null);
            assert_eq!(domain, DomainInfo::disabled("img.example.org", ROUTE));
        }
        let domain = tencent_with_features(json!({"Switch":"off","Content":"[]"}), Value::Null);
        assert!(domain.public && domain.refresh);
    }

    #[test]
    fn tencent_geo_blocking_restricts_public_sharing_but_not_refresh() {
        let blocked = tencent_with_features(Value::Null, json!({"Switch":"on"}));
        assert!(!blocked.public && !blocked.private && blocked.refresh);
        let open = tencent_with_features(Value::Null, json!({"Switch":"off"}));
        assert!(open.public && open.refresh);
    }

    #[test]
    fn unknown_rules_or_ambiguous_sources_cannot_refresh() {
        let host = "img.example.org";
        assert!(!ali_config(host, &json!({})).refresh);
        assert!(ali_config(host, &json!({"DomainConfigs":{"DomainConfig":[]}})).public);
        for name in ["back_to_origin_url_rewrite", "condition", "new_rule"] {
            let cfg = json!({"DomainConfigs":{"DomainConfig":[{"Status":"success","FunctionName":name}]}});
            assert!(!ali_config(host, &cfg).refresh);
        }
        let source = "a-123.cos.ap-beijing.myqcloud.com";
        let mut cfg = json!({"Domain":host,"Status":"online","Https":{"Switch":"on"},"Origin":{"OriginType":"cos","Origins":[source],"ServerName":source}});
        assert!(tencent_config(host, source, &cfg).public);
        cfg["SpecificConfig"] = json!({"Mainland":{"Origin":{"ServerName":"other"}}});
        assert!(!tencent_config(host, source, &cfg).refresh);
        cfg["SpecificConfig"] = Value::Null;
        cfg["Origin"]["BasePath"] = json!("/assets/");
        assert!(!tencent_config(host, source, &cfg).refresh);
        cfg["Origin"]["BasePath"] = Value::Null;
        cfg["Origin"]["PathRules"] = json!([{}]);
        assert!(!tencent_config(host, source, &cfg).refresh);
    }

    #[test]
    fn list_access_alone_never_authorizes_refresh_and_previous_success_is_not_reused() {
        use object_storage_aliyun::{AliyunCredential, AliyunProvider};
        use std::{
            io::{Read, Write},
            net::TcpListener,
        };
        let name = "cdn.example.com";
        let source = "bucket.oss-cn-hangzhou.aliyuncs.com";
        let domain = json!({"TotalCount":1,"Domains":{"PageData":[{"DomainName":name,"SslProtocol":"on","DomainStatus":"online","Sources":{"Source":[{"Type":"oss","Content":source}]}}]}});
        let read = "describeuserdomains";
        let rules = "describecdndomainconfigs";
        let steps = [
            (read, 200, domain.clone()),
            (rules, 200, json!({"DomainConfigs":{"DomainConfig":[]}})),
            (read, 200, domain.clone()),
            (
                rules,
                403,
                json!({"Code":"Forbidden","Message":"hidden-secret"}),
            ),
            (read, 200, domain),
            (
                rules,
                200,
                json!({"DomainConfigs":{"DomainConfig":[{"Status":"success","FunctionName":"back_to_origin_url_rewrite"}]}}),
            ),
            (read, 200, json!({"TotalCount":0})),
        ];
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for (expected, status, body) in steps {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut req = Vec::new();
                let mut buf = [0; 1024];
                while !req.windows(4).any(|s| s == b"\r\n\r\n") {
                    let n = stream.read(&mut buf).unwrap();
                    assert!(n > 0 && req.len() < 64 * 1024);
                    req.extend_from_slice(&buf[..n]);
                }
                let req = String::from_utf8(req).unwrap().to_ascii_lowercase();
                assert!(req.contains(&format!("x-acs-action: {expected}")));
                let raw = body.to_string();
                write!(stream,"HTTP/1.1 {status} TEST\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{raw}",raw.len()).unwrap();
            }
        });
        let cred = AliyunCredential::new("fake", "example").unwrap();
        let p = BuiltProvider::Aliyun(std::sync::Arc::new(
            AliyunProvider::with_endpoint(cred, &endpoint).unwrap(),
        ));
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let target = Bucket {
                name: "bucket".into(),
                kind: object_storage_domain::ProviderKind::Aliyun,
                region: None,
            };
            let initial = discover(&p, &target, None).await.unwrap();
            assert_eq!(initial.len(), 1);
            assert!(initial[0].public && initial[0].refresh);
            let denied = verified(&p, &target, name).await.unwrap_err();
            assert!(denied.contains("权限") && !denied.contains("hidden-secret"));
            assert!(
                verified(&p, &target, name)
                    .await
                    .unwrap_err()
                    .contains("回源路径")
            );
            assert!(
                verified(&p, &target, name)
                    .await
                    .unwrap_err()
                    .contains("解绑")
            );
        });
        server.join().unwrap();
    }
}
