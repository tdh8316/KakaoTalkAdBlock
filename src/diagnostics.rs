use crate::cosmetic::{
    detector::Detection,
    discovery::{Image, ImageCheck, Observation, ProcessInfo},
    profiles::Class,
};

const MARKED_NOTICE: &str = "창 변경 감지 · 차단 해제 후에도 남으면 카카오톡을 다시 실행하세요.";

fn client_label(process: ProcessInfo, check: ImageCheck) -> String {
    let name = match process.image {
        Image::KakaoTalk => "카카오톡",
        Image::KakaoTalkUi => "KakaoTalkUI",
    };
    let Some([a, b, c, d]) = process.version else {
        return format!("{name} · 버전 미확인");
    };
    match check {
        ImageCheck::Signed(_) => format!("{name} {a}.{b}.{c}.{d} · 서명 확인"),
        ImageCheck::Rejected => format!("{name} {a}.{b}.{c}.{d} · 실행 파일 미확인"),
    }
}

/// GUI diagnostics omit window classes, titles, IDs, paths and coordinates.
pub(crate) fn session_summary(scan: &Observation, active_status: Option<&str>) -> String {
    let mut clients = scan
        .processes
        .iter()
        .filter(|p| p.image == Image::KakaoTalk);
    let client = match clients.next() {
        None if scan.skipped_processes > 0 => return "카카오톡 접근 실패".into(),
        None if !scan.processes.is_empty() => return "카카오톡 메인 창 미확인".into(),
        None => return "카카오톡 미감지".into(),
        Some(_) if clients.next().is_some() => return "카카오톡이 여러 개 실행 중입니다.".into(),
        Some(&client) => client,
    };
    let check = scan.image_check(client);
    let label = client_label(client, check);
    if check == ImageCheck::Rejected {
        return label;
    }
    if scan.skipped_windows > 0 {
        return format!("{label}\n창 {}개 조회 실패", scan.skipped_windows);
    }
    let status = if scan.marked {
        active_status.unwrap_or(MARKED_NOTICE)
    } else {
        window_status(scan, client)
    };
    format!("{label}\n{status}")
}

fn window_status(scan: &Observation, client: ProcessInfo) -> &'static str {
    let detector = scan.detector(client);
    if detector.banner().is_some() {
        return "하단 광고 감지";
    }
    let mut qt = false;
    for w in scan
        .windows
        .iter()
        .filter(|w| w.visible && w.process == client.key)
    {
        if detector.detect(w.id) == Detection::SuspectedAd {
            return "광고 판정 보류 · 창 구조 불일치";
        }
        qt |= Class::identify(&w.class) == Class::Qt6;
    }
    if qt {
        "지원하지 않는 화면"
    } else {
        "차단 대상 없음"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cosmetic::{
        discovery::{ProcessKey, Relation, WindowId, WindowSnapshot},
        geometry::Rect,
        profiles::TitleHint,
    };

    fn client() -> ProcessInfo {
        ProcessInfo {
            key: ProcessKey {
                pid: 912345,
                created: 987654321,
            },
            image: Image::KakaoTalk,
            version: Some([1, 2, 3, 4]),
            standard_path: true,
        }
    }

    #[test]
    fn distinguishes_missing_unsupported_ambiguous_and_partial_scans() {
        let mut scan = Observation::default();
        assert!(session_summary(&scan, None).contains("카카오톡 미감지"));
        scan.skipped_processes = 1;
        assert!(session_summary(&scan, None).contains("접근 실패"));
        scan.processes.push(client());
        assert!(session_summary(&scan, None).contains("실행 파일 미확인"));
        scan.checked_images
            .push((client(), ImageCheck::Signed([1, 2, 3, 4])));
        scan.skipped_windows = 1;
        assert!(session_summary(&scan, None).contains("창 1개 조회 실패"));
        scan.skipped_windows = 0;
        scan.marked = true;
        assert!(session_summary(&scan, None).contains("다시 실행"));
        let active = session_summary(&scan, Some("광고 차단 중"));
        assert_eq!(active, "카카오톡 1.2.3.4 · 서명 확인\n광고 차단 중");
        assert!(!active.contains("다시 실행"));
        scan.processes.push(client());
        assert!(session_summary(&scan, None).contains("여러 개"));
    }

    #[test]
    fn only_verified_clients_show_as_signed() {
        let mut scan = Observation::default();
        scan.processes.push(client());
        for checked in [false, true] {
            if checked {
                scan.checked_images
                    .push((client(), ImageCheck::Signed([1, 2, 3, 4])));
            }
            let text = session_summary(&scan, None);
            assert_eq!(text.contains("카카오톡 1.2.3.4 · 서명 확인"), checked);
            assert_eq!(text.contains("실행 파일 미확인"), !checked);
            assert!(!text.contains("UI 규칙"));
            assert!(!text.contains("앱 v"));
        }
    }

    #[test]
    fn signed_build_can_report_an_applied_filter_without_claiming_review() {
        let mut scan = Observation::default();
        scan.processes.push(client());
        scan.checked_images
            .push((client(), ImageCheck::Signed([1, 2, 3, 4])));
        scan.marked = true;
        let text = session_summary(&scan, Some("광고 차단 중"));
        assert!(text.contains("서명 확인"));
        assert!(text.contains("광고 차단 중"));
        assert!(!text.contains("지원되는 카카오톡 버전"));
    }

    #[test]
    fn empty_scan_shows_only_the_status() {
        let scan = Observation::default();
        assert_eq!(session_summary(&scan, None), "카카오톡 미감지");
    }

    #[test]
    fn summary_never_echoes_raw_window_data() {
        let mut scan = Observation::default();
        scan.processes.push(client());
        scan.checked_images
            .push((client(), ImageCheck::Signed([1, 2, 3, 4])));
        scan.windows.push(WindowSnapshot {
            id: WindowId(0xabcde),
            process: client().key,
            relation: Relation::TopLevel { owner: None },
            class: "Qt6-private-info-QWindowIcon".into(),
            rect: Rect {
                left: -1234,
                top: 0,
                right: 0,
                bottom: 9999,
            },
            visible: true,
            style_visible: true,
            title: TitleHint::Unknown,
            dpi: 144,
        });
        let text = session_summary(&scan, None);
        assert_eq!(text, "카카오톡 1.2.3.4 · 서명 확인\n지원하지 않는 화면");
        for private in [
            "private-info",
            "912345",
            "987654321",
            "abcde",
            "-1234",
            "9999",
        ] {
            assert!(!text.contains(private));
        }
    }
}
