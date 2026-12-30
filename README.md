# momsory

폴더 기반의 Winamp 감성 오디오 플레이어.
**Rust + Tauri 2 + Svelte 5** — 화면(Svelte)과 오디오/상태(Rust)를 분리한 구조.

> 공개 저장소: <https://github.com/zagk/momsory> · 최신 릴리스: <https://github.com/zagk/momsory/releases/latest>
> (Windows 설치 파일과 자동 업데이트용 `latest.json`이 GitHub Releases에 게시됩니다)

## 현재 구현

### Rust — `crates/audio-core` (Tauri를 모르는 순수 오디오 엔진)
- 디코딩: `symphonia` (mp3, flac, wav, ogg/vorbis, m4a/aac)
- 리샘플링: `rubato` (트랙 레이트 → 출력 장치 레이트, sinc 보간)
- 출력: `cpal` (f32/i16/u16/i32 지원)
- 실시간 콜백: 락·할당 없는 ring buffer 소비 + 볼륨 게인만 적용
- 디코더 워커 스레드: 명령 처리 → 디코딩 → 리샘플 → **10밴드 EQ** → **스펙트럼 FFT** → ring 채우기
- 트랙/시크마다 새 ring + consumer를 콜백에 전달해 이전 버퍼 오디오가 새지 않음
- **WASM DSP 체인**: 디코드 → 리샘플 → **WASM 플러그인들** → EQ → 스펙트럼 → ring. 플러그인 출력은 유한값·±1로 클램프, 트랩 시 자동 우회 후 오류 보고
- **ReplayGain** (`replaygain.rs`): 태그의 트랙/앨범 gain(dB)·peak를 선형 게인으로 변환. 감쇠는 10^(dB/20), **부스트는 peak가 있을 때만** 적용하며 1/peak로 리미팅(peak 없으면 부스트 무시), 범위 0.01~4.0. 디코드/리샘플 단계에서 스트림별 적용, `set_stream_gain`으로 모드 전환 즉시 반영
- **갭리스 재생**: `set_next_track`으로 다음 곡을 미리 예약 → 현재 스트림 EOF 시 **같은 ring buffer에 다음 스트림을 연속으로 append**(별도 consumer 교체 없음). `TrackAdvanced { from_serial, to_serial, boundary_frames }` 이벤트로 경계 프레임을 알리고, `played_frames`/`track_offset_frames`로 경계 이후 위치를 새 트랙 기준으로 계산. 시크 시 예약 유지, 미예약/실패 시 기존 `TrackEnded` 폴백
- 재생 / 일시정지 / 시크 / 볼륨 / 정지, 트랙 종료·오류 이벤트
- **10밴드 그래픽 EQ** (`eq.rs`): 31Hz~16kHz 피킹 biquad(±12dB), ON/OFF 바이패스
- **스펙트럼 분석** (`spectrum.rs`): 최종 출력(리샘플+EQ 후)을 2048 FFT → 32개 로그 밴드(30Hz~16kHz, 0..1)로 변환. 활성화 중일 때만 계산

### Rust — `crates/app-core` (상태의 단일 진실 원천)
- 재생 상태, 대기열, 현재 인덱스, 볼륨, 오류
- **폴더/파일 추가**: 재귀 스캔, 중복 제거, 여러 소스 누적. 트랙·폴더 라벨·커버 경로 포함
- **폴더 커버 자동 인식**: 폴더 내 이미지(jpg/jpeg/png/webp/bmp/gif)에서 `cover` → `folder` → `front` → `album` → `artwork` → `thumb` → 이름순 우선 선택. 하위 폴더에 이미지가 없으면 상위(소스 루트까지) 커버 상속
- 커버 바이트 제공(`read_cover_bytes`): 이미지 확장자 검증 + 12MB 제한. 표시용 `read_cover_thumb_bytes`는 512px 이하 JPEG 썸네일로 축소(원본이 작거나 디코드 불가면 원본 유지, 동시 2개로 제한)해 WebView 메모리 증가를 막음
- **재생 모드**: 반복(off/all/one), 셔플(Fisher-Yates, 현재 곡 기준 순서)
- **ReplayGain 모드**: `off`/`track`/`album` (설정 저장). 태그에서 `ReplayGainTrackGain/Peak`, `ReplayGainAlbumGain/Peak` 파싱(`"-7.13 dB"` 등), 앨범 모드는 앨범 태그가 없으면 트랙 태그로 폴백. 재생 시작·모드 변경·갭리스 다음 곡 예약 시 각 트랙의 선형 게인을 계산해 엔진에 전달
- **갭리스 예약/핸드오프**: 현재 곡 재생 시 다음 곡(반복/셔플 규칙 반영: 한 곡 반복은 같은 곡, 전체 반복은 순환)의 경로·게인·serial을 미리 예약. `TrackAdvanced` 이벤트로 받은 경계 프레임에 재생이 도달하면 UI의 현재 곡/셔플 위치를 전환하고 그 다음 곡을 이어서 예약. 시크·큐 변경·반복/셔플 변경 시 예약을 갱신
- **EQ 상태**: enabled, 10밴드 게인
- **보기 방식**: 재생목록 보기 `playlistView` = `list` / `gallery` / `thumbnail` / `masonry`, 라이브러리 보기 `libraryView` = `list` / `grid` / `thumbnailTracks` (설정에 저장·재시작 복원; `thumbnailTracks`는 `섬네일 트랙` 보기로 섬네일 아래에 접기 가능한 곡 목록 표시, 예전 설정의 `thumbnail` 값은 `thumbnailTracks`로 마이그레이션). 왼쪽 라이브러리는 폴더별 그룹(폴더 라벨·커버·곡 수·총 길이)
- **인윈도우 레이아웃 (`layout`)**: `LayoutConfig { version: 1, preset: "default"|"player-top"|"library-right"|"custom", root }` — row/column 분할 트리(leaf: `library`/`player`/`playlist`, 각 leaf에 `hidden`), 각 자식 크기는 px 숫자 / `"auto"`(내용 크기) / `"fill"`(남는 공간) 중 하나이고 분할마다 `fill` 정확히 1개. `set_layout(layout)`이 버전·패널 중복/누락·크기 개수·깊이를 검증하고 px를 클램프(라이브러리 220~560, 플레이어 ≥140, 재생목록 ≥120)해 설정 `layout`에 저장합니다. `libraryWidth`(기본 310px)는 트리의 라이브러리 px와 동기화되고, `libraryHidden`/`playlistHidden`은 leaf의 `hidden`과 동기화됩니다. 버전 없는 기존 설정은 `libraryWidth`/`libraryHidden`/`playlistHidden`에서 기본 트리로 마이그레이션되어 시작 시 저장되고, 잘못된/알 수 없는 layout은 기본 트리로 폴백합니다.
- **화면 설정 (`appearance`)**: `Appearance { library, playlist }` 각각 `AppearanceSettings { titleSize(10~24px), titleColor(#rrggbb), trackSize(9~22px), trackColor(#rrggbb), thumbnailScale(60~160%, 기본 100) }`(기본 `13px / #e3eaf2 / 12.5px / #c6d2e0 / 100%`). `set_appearance(scope, settings)`가 범위 클램프·비정상 수치 기본값 폴백·색상 `#rrggbb` 소문자 정규화(잘못된 색은 기본값) 후 `settings.json`의 `appearance`에 저장하고 `PlayerState.appearance`로 전달. 잘못된 저장값도 로드 시 정규화
- **종료 시 트레이 (`closeToTray`)**: 기본 켜짐(이전 설정 파일 호환). `set_close_to_tray(enabled)`로 저장. 켜짐이면 창 닫기(Alt+F4 포함)는 종료하지 않고 트레이로 숨김(트레이 "종료" 메뉴·`Ctrl+Q`는 완전 종료), 끄면 트레이 아이콘을 제거하고 창을 닫을 때 프로세스가 완전히 종료됨
- **곡 배경색 (`trackColors`)**: `BTreeMap<Track.id, "#rrggbb">` — 재생목록 곡(및 사이드바 트리 곡)을 우클릭해 지정한 바탕색. `set_track_color(track_id, color: Option)`은 대기열에 있는 `Track.id`만 허용, `Some("#rrggbb")`는 소문자로 정규화해 저장(잘못된 색은 오류), `None`/빈 문자열은 지정 해제. 설정 `trackColors`에 저장·`PlayerState.trackColors`로 전달하며, 로드 시 잘못된 색 항목은 제거
- **삭제 시 확인 (`confirmDelete`)**: 기본 켜짐(이전 설정 파일 호환), `set_confirm_delete(enabled)`로 저장. 삭제 전에 확인 메시지를 띄울지만 결정(내용·동작은 `deleteToTrash`에 따름). 옵션의 음악 폴더 ✕(`remove_source`)는 파일을 삭제하지 않고 라이브러리에서만 제외하며, 확인이 켜져 있으면 확인 창만 띄움
- **삭제 시 휴지통으로 이동 (`deleteToTrash`)**: 기본 꺼짐(이전 설정 파일 호환), `set_delete_to_trash(enabled)`로 저장. `delete_track(index, to_trash)` / `delete_folder(folderKey, to_trash)`:
  - `to_trash = false`(기본): 파일은 그대로 두고 재생목록에서만 제거(`remove_track`/`remove_folder` — `excludedTracks`에 기록되어 재시작 후에도 유지, 폴더를 다시 추가하면 복원)
  - `to_trash = true`: `recycle.rs`의 `SHFileOperationW(FO_DELETE, FOF_ALLOWUNDO)`로 **Windows 휴지통으로 이동**(`\\?\` verbatim 접두사 제거, 무음·오류 UI 없음). 재생 중/갭리스 예약된 파일은 핸들을 먼저 놓도록 재생 정지, 대기열에서 제거하되 `excludedTracks`에는 넣지 않음(휴지통에서 복원 후 재스캔 시 다시 인식). 삭제한 곡의 `trackColors`·단일 파일 소스도 정리
- **설정·라이브러리 저장 위치 (휴대용)**: 기본은 `%APPDATA%\com.momsory.desktop\settings.json` + `library-index.sqlite3`. `set_portable_storage(enabled)`로 실행 파일이 있는 폴더(`<exe dir>/settings.json`, `<exe dir>/library-index.sqlite3`)에 저장하도록 전환 — 현재 설정 파일과 SQLite 인덱스(+`-wal`/`-shm`/`-journal`)를 복사한 뒤 활성 경로를 바꾸고, 해제 시 최신 설정·인덱스를 앱 데이터 폴더로 되돌린 뒤 실행 파일 폴더의 사본을 제거. 시작 시 `<exe dir>/settings.json`이 있으면 자동으로 휴대용으로 로드. 사용자 스킨·플러그인(`data_dir`)은 모드와 무관하게 항상 앱 데이터 폴더에 유지. `PlayerState.portable`·`storageDir`로 UI에 표시
- **라이브러리/재생목록 데이터 분리**: 라이브러리 목록(`library_tracks` — `settings.sources` 전체 스캔)과 재생목록(`queue`)을 독립적으로 관리합니다. 라이브러리 창에 폴더/파일을 끌어다 놓거나 옵션에서 폴더를 추가하면 `add_library_paths`가 `sources`와 `libraryOnlySources`에 등록하고 라이브러리에만 표시하며 재생목록에는 넣지 않습니다. 재생목록 창에 끌어다 놓으면 `add_playlist_paths`가 스캔한 곡을 `queue`와 `playlistExtras`(명시적 곡 경로)에만 추가하고 `sources`/라이브러리/옵션 폴더 목록은 바꾸지 않습니다. 두 목록은 재시작·재스캔 후에도 각각 유지되고(기존 `sources`는 하위 호환으로 자동 재생목록 유지), 라이브러리 곡 클릭 재생(`play_library_path`)은 필요할 때 재생목록에 추가합니다. 재생목록에서 곡을 삭제(`remove_track`)해도 라이브러리 곡/소스는 유지되며(휴지통으로 이동한 경우에만 파일과 라이브러리에서 제거), 폴더 변경 감시도 라이브러리 전용 소스의 새 파일을 재생목록에 자동 추가하지 않습니다. 네이티브 드래그 드롭은 포인터가 놓인 패널(`.sidebar`/`.playlist`)을 판별해 각 명령으로 라우팅하고, 드롭 오버레이에 대상을 표시합니다. 라이브러리의 폴더·곡을 재생목록 패널로 끌어다 놓으면 `add_library_paths_to_playlist`가 재생목록에만 append(중복 무시, `playlistExtras`에 기록)합니다. 라이브러리 목록에서 곡/폴더를 삭제하면(`delete_library_track`/`delete_library_folder`, `deleteToTrash` 꺼짐) 파일과 재생목록을 유지한 채 라이브러리에서만 숨기고 `excludedLibraryTracks`/`excludedLibraryFolders`에 기록해 재시작·재스캔·파일 변경 감시 후에도 숨김을 유지하며(같은 경로를 라이브러리에 다시 추가하면 복원), `deleteToTrash` 켜짐이면 파일을 Windows 휴지통으로 이동하고 재생목록의 해당 곡도 함께 제거합니다
- **재생목록 관리**: 곡 제거(제외 목록에 기록 → 재시작 후에도 유지, 해당 폴더를 다시 추가하면 복원), 폴더 단위 제거, **소스 제거**(`remove_source(path)` — 지정한 음악 폴더/파일 소스를 설정에서 제거하고 그 안의 모든 곡(하위 폴더 포함)을 대기열에서 제거, 재시작 후에도 유지, 일반 경로와 `\\?\` 경로 모두 매칭), 수동 드래그 순서 저장, M3U 저장·불러오기(절대경로·`file://` URL·상대경로 지원, UTF-8 확장 M3U). M3U의 재생 가능한 항목은 **재생목록에만 추가**됩니다(`playlistExtras`로 저장, 소스·라이브러리 카탈로그는 변경하지 않음 — 이미 라이브러리에 있는 곡은 메타데이터를 재사용하고 나머지는 파일을 스캔, 제외 기록은 해제). 따라 셔플·갭리스·순서 저장이 갱신되고 폴더 재스캔·재시작 후에도 유지됩니다. **저장·연 M3U 파일 경로 기억(`m3uPaths`)**: `export_m3u`/`import_m3u`가 성공하면 정규화한 파일 경로를 최근 순으로 설정에 저장하고 `PlayerState.m3uPaths`로 전달합니다(같은 파일은 중복 없이 맨 앞으로 이동). 재생목록 메뉴를 열 때 `sync_m3u_paths`가 아직 존재하는 파일만 남기고 사라진 파일은 목록과 설정에서 제거하며, 앱 시작 시에도 없는 파일은 정리됩니다
- **재생목록 정렬**: `sort_queue(key, descending)` — `title` / `artist` / `album` / `duration` / `fileName` / `folder`. 대소문자 무시 비교, 2차 기준(아티스트→제목, 앨범→아티스트→제목 등)으로 안정 정렬, 아티스트·앨범이 없는 곡은 방향과 무관하게 뒤로. 현재 곡은 `current_index`가 따라가 재생/일시정지가 유지되고, 셔플 순서 재구성·갭리스 다음 곡 재예약 후 `trackOrder` 저장
- **고급 검색** (`search.rs`): 공백 구분 다중어(AND), `"문구"`, `-단어`(제외), 필드 지정 `title:` `artist:` `album:` `file:`(파일명+상대경로) `path:`(절대+상대경로) `folder:`(폴더 라벨+절대 폴더) `ext:`(확장자 정확 일치), 필드에 큰따옴표 값(`artist:"Pink Floyd"`), 알 수 없는 접두사(`foo:bar`)는 일반 텍스트로 검색. `search_queue(query)`가 대기열 순서의 일치 인덱스 목록 반환
- **스마트 재생목록**: `SmartPlaylist { name, query }`를 설정(`smartPlaylists`)에 저장하고 `PlayerState.smartPlaylists`로 UI에 전달. `save_smart_playlist(name, query)` — 이름(공백 제거, 1~40자)·검색식(파싱 가능한 항목 1개 이상) 검증, 같은 이름(대소문자 무시)은 덮어쓰기, 최대 20개. `delete_smart_playlist(name)` — 대소문자 무시 삭제(없으면 무동작). 설정 저장으로 재시작 후에도 유지
- **스냅샷 시퀀스**: 모든 `PlayerState`에 단조 증가 `stateSeq`를 부여해 이벤트(`player:state`)와 명령 응답(`get_state`)이 엇갈려 도착해도 UI가 오래된 스냅샷을 무시하도록 함
- 트랙 종료 시 반복/셔플 규칙에 따라 자동 다음 곡
- **SQLite 메타데이터 인덱스** (`index.rs`, `rusqlite` 0.44 bundled): `<config>/library-index.sqlite3`의 `tracks(path_key PK, mtime_ns, size_bytes, meta_json)`에 파일별 태그 파싱 결과(제목·아티스트·앨범·길이·트랙번호·ReplayGain…)를 캐시
  - 스캔 시 파일의 `mtime_ns`와 `size`가 캐시와 같으면 lofty 태그 읽기를 생략하고 캐시 사용, 바뀐/새 파일만 태그를 읽어 **한 트랜잭션으로 일괄 upsert**
  - 전체 스캔 후 현재 대기열에 없는 행은 정리(`retain`). DB가 없거나 손상·스키마 불일치(`PRAGMA user_version`)면 태그에서 조용히 재구축(캐시는 best-effort — 인덱스 오류가 스캔을 실패시키지 않음). 설정 경로가 없는 코어(테스트 등)는 인덱스 없이 동작
- **이벤트 기반 증분 스캔** (`apply_fs_changes(changed: &[PathBuf])`): 감시자가 모은 변경 경로만 반영
  - 오디오 추가/수정/삭제, 파일·폴더 이름 변경(구 경로 제거 + 새 경로 추가). 새 폴더는 재귀 스캔하고, 이미 알려진 폴더의 디렉터리 이벤트는 직계 파일만 확인(큰 폴더에서 파일 변경 시 전체 재순회 방지)
  - 이미지(커버) 추가·삭제 시 해당 폴더와 하위 폴더 트랙의 커버를 상위 폴더까지 고려해 재해석(가까운 폴더 우선, 삭제 시 상위 커버로 폴백). 단일 파일 소스와 그 부모 폴더의 커버 변경도 처리
  - 기존 순서 유지, 새 파일은 경로순으로 뒤에 추가. 재생 중인 곡이 남아 있으면 재생 유지(인덱스 추적 + 갭리스 예약 갱신), 사라지면 정지. `excludedTracks` 유지, 삭제된 파일/폴더의 인덱스 행 제거, `trackOrder` 저장
- **전체 재스캔**: `rescan_sources()` — 시작 시 복원, 감시 재설정·백엔드 오버플로(`need_rescan`) 시 사용. 시작 복원과 같은 `scan_sources` 로직 공유, `added`/`removed`/`updated`/`changed` 반환
- **백그라운드 초기 스캔**: `new_deferred(config)`는 대기열이 빈 상태 + `PlayerState.scanning=true`로 시작. 호스트가 `begin_scan()`(소스·제외 목록·수동 순서 스냅샷, `scanProgress={0,0}`) → `run_background_scan(request, &cancel, &mut on_progress)`(워커 스레드, 자체 SQLite 연결로 락 밖에서 태그/인덱스 읽기·정리) → `finish_background_scan(request, BackgroundScan { tracks, cancelled, scanned, total })`로 대기열을 반영. `on_progress(0,total)`로 시작해 오디오 파일마다 `(scanned,total)`을 보고하고, `cancel`(AtomicBool)이 켜지면 다음 파일 경계에서 중단(부분 트랙 반환, 인덱스 `retain` 생략). 취소된 스캔은 부분 대기열만 반영하고 전체 재스캔을 하지 않으며, 완료 스캔이 중간에 소스·제외·순서가 바뀌었으면 `rescan_sources()`로 재조정. 결과가 그대로여도 `state_dirty`로 `scanning=false`·`scanProgress=None` 스냅샷을 UI에 보냄(빈 라이브러리 포함). `set_scan_progress(scanned,total)`은 스캔 중에만 `PlayerState.scanProgress`를 갱신. `new()`는 기존처럼 동기 복원(테스트/도구용). 큐 조정 로직은 `reconcile_queue`로 공유
- **백그라운드 폴더 추가 스캔**: `add_paths` 커맨드는 이제 **즉시 반환**하고 `momsory-add-scan` 워커 스레드가 큰 폴더를 **락 밖에서** 스캔합니다. `begin_add_scan(paths)`(경로 canonicalize·제외 목록 정리·`scanning=true`, `scanProgress={0,0}`; 이미 스캔 중이면 오류) → `run_add_paths_scan(AddScanRequest, &cancel, &mut on_progress)`(추가한 경로만 count+walk+태그 읽기, `on_progress(0,total)`부터 파일마다 진행, 카운트/워크 중에도 취소 확인, 기존 인덱스 행은 삭제하지 않고 새 행만 upsert) → `finish_add_paths_scan(request, AddScanOutcome)`(현재 큐 뒤에 새 트랙만 추가, 기존 큐 순서·재생 유지, source 등록, `trackOrder`/`libraryFolderOrder` 저장, `scanning=false`·`scanProgress=None`; 취소 시 부분 트랙 유지, 오류만 있으면 `state.error`). 진행률은 `set_scan_progress`로 ~90ms 스로틀 상태 스냅샷에 반영되고 `cancel_scan`이 같은 취소 플래그를 사용합니다. UI는 옵션 패널 `음악 폴더` 섹션의 진행률 카드(진행률·`n / total곡`·`스캔 취소`, 추가 버튼 `불러오는 중… N%` 비활성)와 기존 큐가 있을 때 상단 중앙 `.scan-banner`(진행률 바·곡 수·`스캔 취소`)로 표시합니다. 스레드 생성 실패 시 `abort_scan()`으로 `scanning`을 해제하고 오류 반환
- **사용자 템플릿(심볼)**: `CustomTemplate { name, element }`를 설정(`customTemplates`)에 저장하고 `PlayerState.customTemplates`로 UI에 전달. `save_custom_template(name, element)` — 이름(공백 제거 1~40자, 제어 문자 금지), `skin-core` `Element` 역직렬화로 **Container만** 허용(크기 8~4000px), 정규화된 요소 JSON으로 저장, 이름 대소문자 무시 덮어쓰기, 최대 20개. `delete_custom_template(name)` — 대소문자 무시 삭제(없으면 무동작). 설정 저장으로 재시작 후에도 유지
- **폴더 감시 설정**: `watchFolders`(기본 켜짐, 이전 설정 파일에 없으면 켜짐으로 간주) — 변경 시 설정 저장 + 상태 스냅샷으로 호스트에 전달
- **스킨 상태**: 활성 스킨 id, 사용 가능한 스킨 목록. 내장 "Modern (기본)" + 내장 `odyssey`(Odyssey Synth) + 사용자 스킨(`<실행 파일 폴더>/skins/<id>/`). 저장된 스킨이 없어지면 기본 UI로 폴백. (스킨 메이커 전용 숨김 템플릿 `modern`은 목록에 노출되지 않음)
- **스킨 저장/삭제(메이커용)**: `save_user_skin` — 스킨 JSON을 `skin-core`로 검증(진단 메시지 반환)하고 에셋 data URL을 디코드·경로 검증 후 `<실행 파일 폴더>/skins/<id>/`에 기록, 다시 로드해 무결성 확인. 내장 id(`modern`·`odyssey`)와 `default`는 예약되어 거부, 실패 시 새로 만든 폴더 롤백. `delete_user_skin`은 사용자 스킨 id만 허용(내장 거부)해 해당 스킨 폴더를 Windows 휴지통으로 이동하고, 활성 스킨이었으면 기본 Modern으로 되돌려 저장
- **플러그인 관리**: `<config>/plugins/<id>/plugin.json` + `.wasm`(DSP) / `.js`(시각화) 사용자 플러그인과 내장 플러그인(DSP 1 + 시각화 1 + 액션 1 + 아날로그 VU 1). `pluginsEnabled` 순서대로 DSP 엔진 체인을 재구성하며, DSP 활성화는 실제 로드·ABI 검증·파라미터 초기화를 통과해야만 적용. 런타임 트랩은 오류 배너로 알리고 엔진이 해당 플러그인을 우회. 재시작 시 사라진 플러그인 id/시각화 id/액션 id는 종류별로 정리
- **플러그인 파라미터**: `pluginParams`(플러그인 id → 파라미터 id → 값)에 저장, 범위 클램프, 체인 인스턴스 생성 시 `set_param`으로 초기화하고 활성 중 변경은 `set_plugin_param`으로 **재생성 없이 라이브 반영**
- **시각화 플러그인**: `activeVisualizer`(최대 1개 활성) 설정 저장, `get_visualizer_script`로 JS 소스 제공. 활성 시 DSP 체인과 독립적으로 동작
- **액션 플러그인 + 내장 `album-cover-finder`**: `kind:"action"` + `action`·`menuLabel`을 가진 선언형 플러그인. `actionPluginsEnabled`에 활성 id를 저장하며(내장 `plugins/album-cover-finder/plugin.json`, `action:"cover-finder"`, `menuLabel:"커버 찾기"`), 플러그인을 켜면 곡/폴더 우클릭 메뉴(`TrackColorMenu.svelte`)에 **커버 찾기**가 추가됩니다. `find_cover_for_track(track_id)`는 코어 잠금을 풀고 작업 스레드에서 iTunes Search API로 앨범을 검색·매칭(앨범명·아티스트 유사도 점수)한 뒤 고해상도 아트워크(600×600)를 내려받아 곡 폴더에 `cover.jpg`/`cover.png`로 저장합니다. 같은 이름의 `cover.*`(확장자 무관)나 이전에 생성한 `cover-YYYY-MM-DD-N` 파일이 있으면 기존 파일을 보존하고 오늘 날짜·다음 번호를 붙인 `cover-YYYY-MM-DD-N.<ext>`(예: `cover-2026-12-19-1.jpg`)로 저장하며, 스캐너 우선순위도 날짜·번호가 큰 최신 커버를 먼저 선택하도록 확장했습니다. `refresh_affected_covers`로 같은 폴더/하위 폴더 곡들의 `cover_path`를 갱신합니다. 프론트는 `refreshState()` 후 `invalidateCover()`·`coverRevision`으로 Blob 캐시를 무효화해 커버를 즉시 다시 표시하고, 결과(매칭 앨범·아티스트·적용 곡 수·제공자)를 토스트로 안내합니다. 플러그인이 꺼져 있으면 메뉴가 숨겨지고 백엔드 명령도 거부합니다
- **아날로그 VU 미터 플러그인 + AIMP 스킨**: 내장 `plugins/vumeter/plugin.json`(`kind:"vumeter"`, `id:"vumeter"`)을 켜면 Now Playing 오른쪽의 시각화 자리에 아날로그 바늘 VU 미터가 표시됩니다. 스킨은 `plugins/vumeter/meter1.zip`, `meter2.zip`을 **압축 해제·수정 없이 ZIP 그대로 메모리에서 읽고**(`zip` crate, `skin.ini`+PNG), 런타임에는 아래 `plugins/vumeter/` 폴더들의 `*.zip`(0바이트·손상 ZIP 제외) 또는 `skin.ini`가 든 하위 폴더를 같은 이름 규칙으로 자동 인식합니다: `%APPDATA%\com.momsory.desktop\plugins\vumeter\`, 실행 파일 옆 `plugins\vumeter\`, 현재 작업 폴더의 `plugins\vumeter\`, 그리고 개발 빌드에서는 저장소의 `plugins/vumeter\`(내장 `meter1`/`meter2`와 같은 id의 외부 파일은 내장을 덮어쓰지 않고 무시). 목록은 미터 우클릭 시 다시 읽습니다. AIMP Analog 스펙의 `[VU_L]`/`[VU_R]`(듀얼 패널 `L_0/L_1/L_2`, `R_0/R_1/R_2`, 배경 `BG.png`)과 단일 패널 `[VU]`(`0/1/2.png`+`BG.png`)을 지원하며, `MinAngle/MinLevel/ZeroAngle/ZeroLevel/MaxAngle/MaxLevel` 구간 선형 매핑·`PivotPointX/Y` 중심 바늘 회전·`MobilityNegative/MobilityPositive` 공격/릴리즈 계수로 `player:levels`의 스테레오 RMS 레벨을 바늘에 반영합니다. 선언형 스킨(`odyssey`, `Modern Copy`, 사용자 스킨 등)에서는 스킨의 `Spectrum` 슬롯(없으면 `VuMeter` 슬롯)을 같은 아날로그 미터로 대체하며 슬롯 사각형 안에 비율을 유지해 맞추고 우클릭 스킨 변경도 그대로 동작합니다. 재생 중이 아니면 바늘이 최소 위치로 돌아갑니다. **표시된 미터를 우클릭**하면 `vumeter` 폴더의 스킨 목록(내장/사용자 구분)이 나오고 선택 즉시 교체되며 `vumeterSkin`으로 저장됩니다. `get_vumeter_skins(plugin_id)`·`set_vumeter_skin(plugin_id, skin_id)` IPC와 `VuMeterAnalog.svelte`(스킨 렌더·바늘 애니메이션·우클릭 메뉴), `crates/app-core/src/vumeter.rs`(AIMP INI/PNG/ZIP 로더)로 구성됩니다
- 설정 저장(JSON): 볼륨, 추가한 소스 목록(`sources`·`libraryOnlySources`), 재생목록 전용 곡(`playlistExtras`), 라이브러리 목록 삭제 기록(`excludedLibraryTracks`·`excludedLibraryFolders`), 반복/셔플, EQ, 재생목록 보기 방식, 활성 스킨, 폴더 감시(`watchFolders`), 종료 시 트레이(`closeToTray`), 삭제 시 확인(`confirmDelete`), 삭제 시 휴지통으로 이동(`deleteToTrash`), 인윈도우 레이아웃 트리(`layout` — `version`/`preset`/`root`, `libraryWidth`·`libraryHidden`·`playlistHidden`과 동기화), 라이브러리 전용 폴더 순서(`libraryFolderOrder` — 재생목록 큐/`trackOrder`와 별개), 화면 설정(`appearance.library`/`appearance.playlist`), 곡 배경색(`trackColors`), 스마트 재생목록(`smartPlaylists`), 기억한 M3U 파일 경로(`m3uPaths`), 사용자 컨테이너 템플릿(`customTemplates`), `actionPluginsEnabled`, `vumeterSkin` → 재시작 시 복원. 파일 위치는 실행 파일 폴더(휴대용) 또는 `%APPDATA%\com.momsory.desktop`
- `tick()`은 dirty 플래그로 상태 변경 시에만 전체 스냅샷을 만들고, 위치/스펙트럼은 별도로 반환

### Rust — `crates/skin-core` (선언형 스킨 포맷 v1 + AI 친화 툴링)
- `model.rs`: 엄격한 타입 모델(camelCase, 알 수 없는 필드 거부). 요소 트리: 최상위 `rect`는 스킨 기준, `Container` 자식은 컨테이너 좌상단 기준 상대좌표. 형제 순서 = z-order(나중 요소가 위), 컨테이너는 자식보다 먼저(아래) 그려짐. 최대 중첩 8단계·전체 512요소
- **반응형 스킨(`responsive`)**: 모든 스킨의 기본값은 **true**(정규 JSON에서는 true 생략, 고정 크기 스킨만 `"responsive": false`). true면 앱이 스킨 루트 **폭**을 가용 스테이지 폭에 맞춰 늘리고(선언한 `size.width` 미만으로 줄이지 않음) **높이도 플레이어 도크 높이에 맞춰 늘리며**(사용자가 플레이어/재생목록 구분선을 아래로 끌어 플레이어를 키우면 선언 높이 이상으로 확장, 투명 빈 공간 없음), 최상위 요소를 앵커 규칙으로 재배치(중첩 컨테이너는 자기 크기 변화에 따라 재귀 재배치). `modern`(Modern Copy 템플릿)은 배경을 사방 고정하고 Now Playing 요소(커버·상태·제목·아티스트·파일·스펙트럼)를 세로 가운데 정렬, 재생 컨트롤(구분선·시간·시크·이전/재생/다음/정지·오른쪽 버튼)을 아래 고정해 키운 높이에서도 기본 Modern처럼 내용은 가운데·트랜스포트는 바닥에 배치됩니다. (기존 내장 Classic 스킨은 제거됨) 편집 캔버스·오프라인 프리뷰는 선언 크기 고정. `skin preview --size WxH`로 임의 크기 결과를 미리 확인 가능(`layout.rs`의 `resize_skin` = `resolvedElements`와 동일 규칙)
- **앱 크롬 테마(`chrome` / `chromePalette`)**: 스킨 패널 바깥의 라이브러리 사이드바·재생목록·옵션/확인 다이얼로그·곡 우클릭 메뉴·토스트 색감을 정합니다. 우선순위: ① `chromePalette`(9색: `panel`, `panelAlt`, `text`, `muted`, `border`, `control`, `onControl`, `accent`, `accentAlt`, CSS 색상 검증)가 있으면 그 팔레트 → ② `chrome: "odyssey"`면 내장 크림 페이퍼/다크브라운/오렌지·레드 프리셋 → ③ `chrome: "default"`면 기존 다크 Modern 크롬(주변 테마 없음) → ④ 둘 다 없으면 **`theme.colors`에서 주변 UI 팔레트를 자동 유도**해 새 스킨 적용 시 주변 UI에 적용. 알 수 없는 프리셋은 `UNKNOWN_CHROME_THEME`, 잘못된 팔레트 색은 `INVALID_CHROME_PALETTE_COLOR` 검증 오류. `chrome`/`chromePalette`는 정규 포맷에서 값이 있을 때만 직렬화되고, 기본값 `responsive`처럼 생략 시 자동 유도 대상이 됩니다
- **주변 UI 팔레트 자동 유도(`src/lib/chrome.ts`)**: `theme.colors`의 의미 있는 토큰 이름(패널/paper, text/ink, muted, line/border, strip/control, cream/strip-text, accent/brand-orange, accent-hot/brand-red 등)을 우선 사용하고, 없는 역할은 대비·명도 규칙으로 계산합니다(panelAlt는 밝은/어두운 패널에 맞춰 혼합, border는 패널↔글자 비율, control/onControl은 패널 명도에 따라 다크 키/라이트 키와 대비 보정, accent는 가장 선명한 색, accentAlt는 보조 강조). 결과는 9개 `#rrggbb` 팔레트이며 App 루트의 `data-chrome`(`default`/`odyssey`/`custom`)과 인라인 `--c-*` 변수로 `src/skin-chrome.css`의 `:is([data-chrome="odyssey"], [data-chrome="custom"])` 규칙에 전달됩니다. 화면 설정의 기본 제목/곡 색(`#e3eaf2`/`#c6d2e0`)은 테마 팔레트가 있을 때 읽기 좋은 팔레트 글자색으로 자동 매핑되고 사용자가 직접 바꾼 색은 유지됩니다
- 위젯 11종: `Image`, `Text`, `Button`, `Slider`, `SeekBar`, `Knob`, `CoverArt`, `Spectrum`, `VuMeter`, `Animator`, `Container`
  - **`Knob`**: `Slider`와 같은 필드(`bind`, `maxBind`, `action`, `style`)를 쓰는 회전 노브. 세로 드래그(140px = 전체 범위), 마우스 휠(볼륨 1% · 시크 2%/노치), 상하/좌우 방향키로 조절. `style.trackColor` 링/트랙, `style.fillColor` 게이지·포인터, `style.thumbColor` 노브 캡, `style.trackHeight` 링 두께(px). 시크는 `bind: player.positionMs`, `maxBind: player.durationMs`, `action: player.seek`; 볼륨은 `bind: player.volume`, `action: player.setVolume`
  - **이미지 기반 슬라이더/노브 리소스(`SliderStyle`)**: `Slider`/`SeekBar`는 `trackResource`(트랙 이미지, 벡터 트랙 대체), `fillResource`(현재 값 비율까지 `clip-path`로 잘리는 채움 이미지), `thumbResource`(썸 이미지, 크기 `thumbSize` 또는 rect 높이)를 지원하고, `Knob`은 `trackResource`(다이얼 배경 이미지)와 `capResource`(중앙 캡 이미지 — 원형 클립, 벡터 링/게이지·포인터는 그대로 동작)를 지원합니다. 리소스가 없거나 비어 있으면 기존 색상 기반 벡터 스타일로 폴백하고, 잘못된 조합(`Slider`의 `capResource`, `Knob`의 `thumbResource`/`fillResource`)은 `UNSUPPORTED_STYLE_RESOURCE`, 없는 리소스는 `UNKNOWN_RESOURCE`로 검증합니다. 스킨 메이커 속성 패널에서 각 리소스를 선택할 수 있고 오프라인 프리뷰도 동일하게 렌더합니다
  - **`VuMeter`**: 스테레오 오디오 레벨로 움직이는 LED 세그먼트 VU 미터. `segments`(4~32, 기본 12), `channels`(`mono`/`stereo`, 기본 stereo — 가로는 L/R 행, 세로는 L/R 열), `orientation`(`horizontal` 기본: 왼쪽→오른쪽 / `vertical`: 아래→위), `style.{lowColor, midColor, highColor, offColor, peakColor}`(테마 색 토큰, 낮음 0~60% · 중간 60~85% · 높음 85~100%, 꺼진 세그먼트·피크 홀드), `style.gap`(px, 기본 2), `style.peakHold`(기본 true). 활성화되면 `set_spectrum_active`가 스펙트럼과 함께 백엔드 스테레오 RMS 레벨을 켜고, `audio-core`의 `SpectrumAnalyzer::levels` → `AudioEngine::levels_snapshot` → `TickResult.levels` → `player:levels` 이벤트 → `player.levels`로 전달됩니다. `SkinVuMeter.svelte` 캔버스가 빠른 어택·느린 릴리즈와 피크 홀드로 LED를 그리고, 오프라인 프리뷰는 playing에서 결정적 레벨 `[0.90, 0.66]`, 그 외 0으로 세그먼트를 렌더합니다. 검증 오류: `INVALID_METER_SEGMENTS`, `INVALID_METER_GAP`, `UNKNOWN_COLOR_TOKEN`
  - **`Container`**: `children`(필수, 모든 위젯·중첩 컨테이너 가능, 자식 rect는 컨테이너 안에 있어야 함), `clip`(기본 true — 넘치는 자식 자르기, false면 밖으로 그리기), `radius`(클립 모서리 px)
  - **`anchor`(모든 요소 공통, 선택)**: `["left","top","right","bottom"]` 중 배열, 기본 `["left","top"]`(생략 시 기본으로 직렬화 생략), `[]`는 양축 가운데. 부모(스킨 루트/컨테이너) 크기가 바뀌면 축마다: 한쪽만 → 그 가장자리 고정(크기 유지) / `left`+`right`(또는 `top`+`bottom`) → 늘이기·줄이기 / 둘 다 없음 → 가운데 유지
  - **레이아웃 재계산** (`layout.rs`): `anchored_rect`, `resize_children`, `resize_skin` — 부모 크기 변경 시 자식을 앵커 규칙으로 재배치하고, 크기가 변한 중첩 컨테이너는 자기 자식까지 재귀적으로 재배치
  - `Image.inset`: `[left, top, right, bottom]`(소스 픽셀) **9-slice** — 모서리는 픽셀 크기 유지, 가장자리·중앙은 늘어남 (리소스 필요, `left+right < rect.width`, `top+bottom < rect.height` 검증). Svelte 렌더러는 CSS `border-image`, 프리뷰는 9개 클립 조각으로 렌더
  - `Animator`: 가로 스프라이트 스트립(`resource`)을 `frames`(2~64) 프레임으로 잘라 `fps`(1~60, 기본 12)로 재생. `loop`(기본 true), `playWhen`(불리언 바인딩 — false면 0번 프레임 표시)
  - `Button.disabledResource`: 비활성 상태에서 흐리게 대신 교체 표시할 리소스
- **창 모양(`shape`) 기능 제거**: 스킨 메이커의 `창 모양 (shape · 앱 전체 창)` 설정과 앱 전체 창 클리핑·마스크·네이티브 `SetWindowRgn` 영역·모양 인식 리사이즈 그립 기능을 삭제했습니다. 스킨은 항상 일반 사각형 창으로 열립니다. 예전 스킨 JSON에 남아 있는 `shape` 필드는 하위 호환을 위해 로드 시 무시하고(사각형 창), `skin fmt`/저장 시 제거됩니다.
- **오프라인 프리뷰 렌더러** (`preview.rs`, resvg 0.51): `render_preview`(기본: 재생 중·프레임 0·기본 픽스처) / `render_preview_with(PreviewOptions { state, frame, fixture })`
  - `state`: `PreviewState` `playing`/`paused`/`stopped` — 트랙 텍스트, `player.status`/`playing`/`paused`/`stopped`, 버튼 alternate 아이콘, 슬라이더 값, `positionText`/`durationText` 변화(stopped는 트랙 없음 → 폴백 텍스트·`0:00`)
  - `frame`: 각 `Animator`의 `frames`로 나눈 나머지로 스프라이트 스트립을 왼쪽으로 이동해 그 프레임 표시
  - `fixture: Option<PreviewFixture>` — 기본값은 제목 "Midnight Drive"·아티스트 "momsory"·앨범 "Demo Album"·파일명 "midnight-drive.mp3"·경로 "C:/Music/midnight-drive.mp3"·225000ms·67000ms·볼륨 0.7·대기열 12곡. 제목·아티스트·앨범·파일명·경로·시간·볼륨·대기열 수를 바꿔 렌더하며 시간은 `PreviewFixture::format_time`으로 `m:ss` 표기(`format_time(225000) == "3:45"`), 슬라이더 채움 비율도 픽스처 시간 기준
  - 중첩 컨테이너는 `<g transform>`+`clipPath`(clip/radius), SVG 에셋은 미리 PNG로 변환해 임베드, 텍스트는 시스템 폰트(fontdb)로 렌더(한글 포함)
- 색/폰트는 기본적으로 `theme.colors` / `theme.fonts` **토큰 이름**을 참조합니다. 예외로 `Text.style.color`는 토큰 대신 리터럴 CSS 색(`#rgb`/`#rrggbb`/`#rrggbbaa`/`rgb()`/`rgba()`)을 쓸 수 있고, `Text.style.fontSize`(4~200px)는 폰트 토큰의 크기를 이 요소에서만 덮어씁니다(스킨 미리보기·앱 렌더러 모두 반영)
- 바인딩/액션 카탈로그: 텍스트 12종(`track.*`, `track.artistAlbum`, `track.location`, `player.statusLabel`, `player.volumeText` …), 불리언 12종(`player.playing`, `player.queueEmpty`, `player.libraryHidden`, `player.playlistHidden`, `player.eqOpen`, `player.replayGainActive` …), 숫자 4종(`player.positionMs`, `player.durationMs`, `player.volume` …), 액션 19종(버튼 17종: `player.togglePlay`, `player.next`, `player.toggleMute`, `player.cycleReplayGain`, UI 제어 `ui.toggleLibrary`/`ui.togglePlaylist`/`ui.openLayout`/`ui.openOptions`, 창 제어 `window.minimize`/`window.close` / 슬라이더 2종: `player.seek`, `player.setVolume`)
- `validate.rs`: 경로·힌트가 붙은 진단 코드(예: `UNKNOWN_BINDING`, `UNKNOWN_COLOR_TOKEN`, `DUPLICATE_ELEMENT_ID` — 트리 전체에서 고유, `RECT_OUT_OF_BOUNDS` — 부모(스킨/컨테이너) 경계 기준, `DUPLICATE_ANCHOR`, `CONTAINER_TOO_DEEP`, `TOO_MANY_ELEMENTS`, `MISSING_ASSET`, `UNKNOWN_CHROME_THEME`, `INVALID_FONT_SIZE`, `ACTION_KIND_MISMATCH`, `SLIDER_BINDING_MISMATCH`) + 에셋 존재/경로 안전성 검사
- `format_skin`: 결정적 정규 포맷(2스페이스, 키 정렬, 후행 개행, 기본 앵커 생략)
- 숨김 **Modern 템플릿** `skins/modern/`(768×281, `responsive: true`, `chrome: "default"`, 최상위 요소 20개·중첩 포함 34개, SVG 22개) — 기본 Modern 플레이어(Now Playing + Transport)를 선언형 스킨으로 그대로 재현한 템플릿. **Modern(기본) 자체도 이 템플릿을 `SkinRenderer`로 렌더링**하므로, Modern을 편집해 아무것도 바꾸지 않고 `Modern Copy`로 저장해도 렌더러·요소·에셋이 같아 픽셀 단위로 동일합니다(저장 전후 스크린샷 diff 0). 카드 그라데이션·우상단 오렌지 글로우(`card-bg.svg`), 112px 커버(둥근 14px, 커버 없을 때 회전 바이닐), 포맷 배지(`badge-bg.svg` + `track.format`, `Image.visibleWhen: "player.hasTrack"`), 32밴드 스펙트럼/JS 시각화 플러그인/아날로그 VU 슬롯, 상태/제목/아티스트·앨범/파일 경로, 시크바+시간, 이전·재생·다음·정지, 셔플·반복·EQ·ReplayGain·음소거·볼륨 슬라이더/값, 우상단 `stage-controls`(라이브러리·재생목록·레이아웃·옵션 + 최소화·닫기 버튼). `Modern (기본)`을 편집할 때 이 템플릿이 `Modern Copy` 초안으로 열리며 모든 버튼이 `btn-*` id로 Skin Maker에서 선택·편집 가능하고 `include_str!`로 앱에 임베드됩니다. 선택 가능한 스킨 목록(`builtin_skins()`)에는 나오지 않고 `builtin_templates()`로만 제공됩니다
- 내장 **Odyssey Synth** `skins/odyssey/`(560×236, `responsive: true`(기본값), `chrome: "odyssey"`, 최상위 요소 41개(중첩 포함 46개), SVG 에셋 16개, 앵커로 가로 확장) — 크림빛 1970s 아날로그 신시사이저 패널 스타일: 9-slice 모듈 박스(`module.svg` inset 5), 컬러 패더 장식(`faders.svg`), 브랜드 스트립(`panel-bg.svg`·`brand.svg`·`badge.svg`), 컬러 키캡 버튼 7종, 우상단 **스킨 네이티브 창 정리 컨트롤**(`stage-controls` 컨테이너: `btn-library`·`btn-playlist`·`btn-layout` — `ui.toggleLibrary`/`ui.togglePlaylist`/`ui.openLayout`). `builtin::ODYSSEY_JSON`/`odyssey_assets()`/`builtin_assets(id)`로 임베드하고 `builtin_skins()`가 나열
- CLI `skin`:
  - `skin inspect` — 위젯/바인딩/액션/앵커 규칙 카탈로그 JSON
  - `skin validate <path>` — JSON 진단 리포트(종료 코드 1 = 실패, `elementCount`는 중첩 자식 포함)
  - `skin fmt <path> [--check] [--stdout]` — 정규화/검사
  - `skin preview <path> [--out <png>] [--scale <n>] [--size <W>x<H>] [--state playing|paused|stopped] [--frame <n>] [--title <text>] [--artist <text>] [--album <text>] [--duration <sec|m:ss>] [--position <sec|m:ss>] [--volume <0..1>]` — 픽스처 상태·애니메이터 프레임·트랙/시간/볼륨을 골라 PNG 미리보기 생성 (기본 playing·frame 0, 출력 `<skin dir>/<id>-preview.png`, JSON에 `state`/`frame`/`fixture`/크기/바이트 수). 시간은 초(`240`) 또는 `m:ss`(`4:00`) 형식, 잘못된 값은 종료 코드 2. `--size`는 다른 루트 크기로 앵커를 재배치해 렌더
  - `skin init <dir> [--force]` — 데모 스킨 복사 생성
- `data_url`: SVG/PNG 등을 `data:` URL로 변환

### Rust — `crates/plugin-host` (WASM 플러그인 호스트, ABI v1)
- `wasmtime` 51 최소 기능(`std`, `runtime`, `cranelift`, `wat`), **코어 WASM 모듈 전용**
- 샌드박스: 플러그인 imports 0개 — WASI·파일·네트워크 불가. `consume_fuel(true)`로 블록마다 연료 5,000,000 지급 → 무한 루프/과도 연산은 트랩
- ABI v1 exports: `memory`, `plugin_abi_version() -> i32`(=1), `alloc(size) -> ptr`(16B 정렬), `process(in_ptr, out_ptr, frames, channels, sample_rate) -> i32`, optional `set_param(index: i32, value: f32) -> i32`(매니페스트에 `params`가 있으면 필수, index = `params` 순서)
- 호스트: `PluginManifest`(plugin.json, 엄격 파싱·kebab id·경로 안전성), `PluginParamSpec`(id/name/min/max/default/step/unit 검증, 최대 16개), `PluginHost::{compile, instantiate}`, `PluginInstance::{process, set_param, apply_params}`(1024프레임 청크, f32 LE, NaN/과대값 클램프, 실패 시 인스턴스 영구 비활성)
- 매니페스트 `kind`: `dsp`(WASM, `wasm` 경로) / `visualizer`(JS, `entry` 경로, 파라미터 불가)
- 내장 예제 DSP `plugins-src/example-dsp`(Rust → `wasm32-unknown-unknown`, 1.5KB): 파라미터 `drive`(0.25~4.0, 기본 1.8)·`mix`(0~1, 기본 1)를 가진 tanh 소프트 새추레이션. `plugins/example-dsp/plugin.wasm`으로 컴파일해 `include_bytes!`로 임베드
- 테스트: 매니페스트/파라미터/종류 검증, 청크 처리, 파라미터 반영·dry 패스스루·누락 export 오류, 불량 ABI/쓰레기 모듈 거부, 무한 루프 연료 트랩 확인

### Tauri — `src-tauri` (얇은 어댑터)
- 호스트 루프 ~30Hz: `tick()` 호출 → `player:state`(변경 시), `player:position`(~10Hz 앵커), `player:spectrum`(재생 중 32밴드)
- 커맨드 73개:
  `get_state`, `add_paths`, `add_library_paths`, `add_playlist_paths`, `add_library_paths_to_playlist`, `play_library_path`, `read_cover`, `read_cover_thumb`, `play_index`, `toggle_pause`, `next_track`, `prev_track`,
  `stop`, `seek`, `set_volume`, `set_repeat_mode`, `set_shuffle`, `set_eq_enabled`, `set_eq_gains`,
  `set_playlist_view`, `set_library_view`, `set_layout`, `open_skin_editor_window`, `set_library_width`, `set_library_hidden`, `set_playlist_hidden`, `set_library_folder_order`, `set_appearance`, `set_close_to_tray`,
  `set_track_color`, `set_confirm_delete`, `set_delete_to_trash`, `set_portable_storage`, `delete_track`, `delete_folder`, `delete_library_track`, `delete_library_folder`, `remove_source`, `remove_all_sources`, `set_spectrum_active`, `clear_error`, `move_track`, `move_folder`, `reveal_in_explorer`, `sort_queue`, `search_tracks`, `save_smart_playlist`, `delete_smart_playlist`,
  `export_m3u`, `import_m3u`, `sync_m3u_paths`, `get_skin_bundle`, `set_skin`, `get_skin_bundle_for`, `save_skin`, `delete_skin`,
  `set_plugin_enabled`, `set_plugin_param`, `get_visualizer_script`, `find_cover_for_track`, `get_vumeter_skins`, `set_vumeter_skin`, `set_replay_gain_mode`,
  `quit_app`, `set_watch_folders`, `get_autostart`, `set_autostart`,
  `app_version`, `check_update`, `install_update`, `cancel_scan`, `save_custom_template`, `delete_custom_template`
- `read_cover`은 `tauri::ipc::Response`로 원시 이미지 바이트를 반환 → JS에서 `ArrayBuffer`/Blob URL. `read_cover_thumb(path, maxSide?)`는 블로킹 풀에서 512px 이하 JPEG 썸네일을 만들어 반환하고, `CoverImage`는 뷰포트 근처에 보일 때만 `<img decoding="async">`를 디코드하고 벗어나면 해제하며 Blob URL LRU 캐시(최대 256개/32MB, `revokeObjectURL`)를 유지해 **스크롤을 내렸다가 다시 올라와도 커버를 디스크에서 다시 읽지 않고 즉시 표시**
- `get_skin_bundle`은 활성 스킨의 매니페스트와 에셋(data URL)을 돌려줌 → WebView는 파일시스템 접근 없음
- **테두리 없는 투명 창(타이틀 바 제거, `decorations: false`, `transparent: true`, `shadow: false`)**: Windows 기본 상단 타이틀 바와 창 외곽 프레임/배경 사각 박스를 제거하고(`html`/`body`/`#app` 배경 투명, 둥근 패널만 페인트), 패널 사이 여백·창 바깥 패딩으로 데스크톱이 그대로 비칩니다(스킨/모던 모두). 사이드바 브랜드 헤더에 **드래그 영역**(`data-tauri-drag-region` — 브랜드/텍스트)과 **최소화(`─`)·닫기(`✕`)** 커스텀 버튼을 둠. `@tauri-apps/api/window`의 `minimize()`/`close()`/`startDragging()`/`isMaximized()`/`toggleMaximize()`를 사용하며 `capabilities/default.json`에 `core:window:allow-close`/`allow-minimize`/`allow-start-dragging`/`allow-start-resize-dragging`/`allow-toggle-maximize`/`allow-is-maximized` 권한 추가. 닫기 버튼은 네이티브 close 핸들러를 타서 `종료 시 트레이` 설정을 그대로 따름(켜짐 → 숨김, 끄짐 → 완전 종료). 투명 창에서도 `WS_THICKFRAME` 리사이즈 프레임은 유지되어 실제 마우스로 오른쪽 경계 -80px·아래 경계 +50px 리사이즈 확인. 추가로 우측 아래 모서리에 대각선 그립(`.window-resize-grip`, 22×22, `nwse-resize` 커서, `aria-label="창 크기 조절 (오른쪽 아래)"`)을 두어 `getCurrentWindow().startResizeDragging("SouthEast")`로 항상 모서리 크기 조절이 가능(실제 마우스 드래그 +70,+40으로 창 확대 확인, Odyssey 크롬에서도 테마 색 적용)
- **시스템 트레이** (`tray-icon`, `종료 시 트레이` 설정 연동): **켜짐**이면 트레이 아이콘을 만들고 아이콘 좌클릭 → 창 복원·포커스, 메뉴(열기 / 재생·일시정지 / 다음 곡 / 이전 곡 / 종료), 창 닫기(Alt+F4 포함)는 종료하지 않고 **트레이로 숨김** — 종료는 트레이 "종료" 메뉴 또는 `Ctrl+Q`(창 상태 저장 후 종료). **끄짐**이면 트레이 아이콘을 제거(`remove_tray_by_id`)하고 창 닫기 요청 시 `exit_app`으로 완전 종료. `set_close_to_tray` 커맨드가 즉시 트레이 생성/제거를 동기화하고 상태 스냅샷을 보냄(`[tray] 트레이 아이콘 표시/제거` 로그)
- **Windows SMTC** (`smtc.rs`, `windows` 0.62 WinRT 직접 구현 — 기존 `souvlaki` 대체): OS 미디어 오버레이(Win+G·잠금 화면·빠른 설정)에 곡 제목/아티스트/앨범/커버(없으면 앱 아이콘)/재생 상태/타임라인 표시. 하드웨어 미디어 키(재생·일시정지 / 다음 / 이전 / 정지 / 앞으로·뒤로 감기)와 오버레이의 재생 제어·시크가 코어로 전달됨
  - **버튼 활성 상태**: `SetIsPlayEnabled`/`Pause`/`Stop`/`Next`/`Previous`/`FastForward`/`Rewind`를 큐 길이·반복 모드·재생 상태·트랙 유/무·길이에 따라 갱신(빈 큐는 모두 비활성, 한 곡·반복 off면 다음/이전 비활성, 정지 중에는 정지·시크 비활성). 상태가 바뀔 때만 호출하고 `[smtc] 버튼 …` 로그로 남김
  - **썸네일 캐시**: 커버 식별자(`경로+mtime+크기`, 없으면 대체 아이콘 `fallback:…`, 둘 다 없으면 `none`)를 추적해 **커버가 바뀔 때만** 파일을 로드하고 `RandomAccessStreamReference`를 재사용(같은 폴더 커버를 쓰는 다음 곡은 로드 없이 `커버 캐시 재사용`, `[smtc] 커버 로드`/`커버 캐시 재사용` 로그). 같은 텍스트 메타데이터에서 커버 파일이 바뀌면 다시 로드하고, 로드 실패 시 대체 아이콘 → 썸네일 없음 순으로 폴백
  - 트랙이 없어지면 `DisplayUpdater.ClearAll()`+`Update()`로 OS 메타데이터를 지우고, 정지(트랙 유지) 시에는 메타데이터를 유지한 채 버튼/상태만 갱신. WinRT 호출은 메인 스레드에서만 수행(호스트 루프는 `run_on_main_thread`로 전달), `[smtc] 트랙: …`/`버튼 …` 로그로 상태 전이 확인 가능
  - WinRT 호출은 메인 스레드에서만 수행하고, 30Hz 호스트 루프는 트랙/상태가 바뀔 때만 간단한 업데이트 페이로드를 `run_on_main_thread`로 전달. 재생 중에는 ~1초마다 타임라인을 동기화
  - 폴더 커버 경로(`\\?\` verbatim)는 WinRT용으로 정규화하고, 커버 로드 실패 시 앱 아이콘 → 아트워크 없음 순으로 폴백
  - 세션 생성/연결 실패는 로그만 남기고 앱은 정상 실행
- **자동 시작** (`tauri-plugin-autostart`): 옵션 **로그인 시 자동 시작** 토글 → Windows `HKCU\...\Run`에 `"<exe 경로>" --hidden` 등록/해제. `--hidden`으로 시작하면 `종료 시 트레이`가 켜진 경우에만 창을 띄우지 않고 **트레이에 상주**하며, 이후 트레이 클릭·두 번째 실행(단일 인스턴스)으로 창을 엽니다(트레이 꺼짐이면 창을 표시)
- **폴더 변경 감시** (`watcher.rs`, `notify` 9): 추가한 소스 폴더(하위 폴더 포함)를 감시하고, 이벤트 경로를 모아 ~0.9초 디바운스 후 `AppCore::apply_fs_changes(&paths)`로 **영향받은 파일/폴더만 증분 반영**
  - 시작 직후 첫 감시는 `watch_initial`로 **전체 재스캔을 예약하지 않음**(백그라운드 초기 스캔이 초기 스캔을 담당하고, 스캔 중 발생한 이벤트는 큐에 쌓여 디바운스 후 증분 반영). 감시 재설정(소스 변경·감시 다시 켜기), 백엔드 오버플로(`need_rescan`), 이벤트 오류 시에는 전체 `rescan_sources()`로 누락을 보정
  - 현재 재생 중인 곡이 남아 있으면 **끊김 없이 계속 재생**(인덱스만 이동, 갭리스 예약 갱신), 재생 중인 파일이 사라지면 정지
  - 기존 순서·수동 정렬(`trackOrder`) 유지, 새 파일은 뒤에 추가, 삭제·이름 변경·커버 변경 반영(제거한 곡은 `excludedTracks` 규칙 유지). 사이드바 **폴더 변경 감시** 토글(설정 `watchFolders`, 기본 켜짐, 이전 설정 파일과 호환)
- **단일 인스턴스** (`tauri-plugin-single-instance`): 두 번째 실행은 인자를 첫 인스턴스에 넘기고 즉시 종료 → 기존 창 복원·포커스 (숨김 실행 중이어도 창이 나타남)
- **창 상태 저장** (`tauri-plugin-window-state`): 크기·위치·최대화만 `<app config>/.window-state.json`에 저장/복원 (보이는 상태는 제외 — 트레이 숨김 후에도 다음 실행에서 정상 표시). 트레이 종료·`Ctrl+Q`는 상태를 명시적으로 플러시한 뒤 종료
- **릴리스 패키징**: `bundle.targets = ["nsis"]`, publisher `momsory` (설치 프로그램은 `momsory_0.1.0_x64-setup.exe`), `bundle.createUpdaterArtifacts = true`(설치 exe 서명 `momsory_0.1.0_x64-setup.exe.sig` 생성)
- **자동 업데이터** (`updater.rs`, `tauri-plugin-updater` 2.14): `tauri.conf.json`의 `plugins.updater.pubkey`에 minisign 공개 키(Ed25519), `plugins.updater.endpoints`에 정적 매니페스트 URL(기본값: 이 저장소의 `https://github.com/zagk/momsory/releases/latest/download/latest.json`, 포크 시 워크플로가 저장소 주소로 자동 치환)
  - `MOMSORY_UPDATER_ENDPOINT`(쉼표 구분 URL 목록) 환경 변수로 실행 시 엔드포인트를 덮어씀(로컬 테스트·사내 미러). 릴리스 빌드는 https만 허용(디버그 빌드는 http 경고 후 허용)
  - `app_version` → 현재 버전 문자열, `check_update` → 최신이면 `null`, 새 버전이면 `{ currentVersion, version, notes, date(Unix 초), target }`(서버 버전 > 현재 버전일 때만), `install_update` → 다시 확인 후 다운로드·서명 검증·설치기 실행. 진행 상황은 `updater:progress` 이벤트(`downloading` `{downloaded,total}` → `installing`)로 전송
  - 서명 키: `keys/momsory.key` + `keys/momsory.key.pub`(`.gitignore`에 `keys/` 등록, 암호 없음). 릴리스 빌드에는 `TAURI_SIGNING_PRIVATE_KEY`(키 내용/경로)와 `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`가 필요하며 `scripts/build-release.ps1`이 `keys/momsory.key`를 읽어 빌드
  - Windows에서 `install_update`는 서명 검증 후 NSIS 설치기를 실행하고 프로세스를 종료(설치기가 새 버전을 재시작). 서명 불일치·네트워크 오류·매니페스트 404 등은 한국어 메시지로 반환
- **백그라운드 초기 스캔**: `AppCore::new_deferred`로 코어를 만든 뒤 `momsory-scan` 워커 스레드에서 `begin_scan` → `run_background_scan(request, &cancel, &mut report)` → `finish_background_scan` 수행. 창이 즉시 뜨고 스캔 중에는 `PlayerState.scanning=true`·`scanProgress`이며, 스레드 생성 실패 시 동기 스캔으로 폴백
  - 진행률 콜백은 첫/마지막 틱과 ~90ms 간격으로 스로틀해 `AppCore::set_scan_progress`로 반영(상태 dirty → 호스트 루프가 `player:state` 송신)
  - `cancel_scan` 커맨드는 스캔 중일 때 `ScanState`의 취소 플래그를 세우고 `true` 반환. 워커는 다음 파일 경계에서 중단하고 stderr에 `[scan] 초기 스캔 취소: n/total곡 (+a -r ~u)`, 완료 시 `[scan] 초기 스캔 완료: n/total곡 (...)` 기록

### Svelte 5 — `src/`
- **라이브러리 사이드바**: 폴더별 그룹(자동 인식 커버 포함). 헤더 왼쪽 `LIBRARY` 옆에 **폴더 수**(`50폴더`, `.folder-count`)를 표시하고 오른쪽에 곡 수(`N곡`)를 표시. 헤더의 **3개 아이콘 토글**로 보기 전환(선택은 `libraryView` 설정에 저장). 상단의 "음악 폴더 추가" 버튼은 옵션과 중복되어 제거(폴더 추가는 옵션 또는 창 드래그&드롭). 루트에 `--lib-title-size/color`, `--lib-track-size/color`, `--lib-thumb-scale` CSS 변수를 설정해 옵션의 화면 설정을 즉시 반영
  - **리스트형**(`list`): 폴더 트리 + 접기/펼치기 + 곡 목록(제목·시간), 클릭 재생 — 폴더 제목(`.dir-head`)과 곡 목록(`.track-btn`)에 각각 앨범 제목/노래 목록 크기·색 적용
  - **섬네일 – 사각 그리드**(`grid`): 정사각 커버 타일(폴더 커버·곡 수 배지·호버 재생 아이콘·폴더명·총 길이/곡 수), 타일 클릭 시 폴더 첫 곡 재생, 현재 곡이 속한 폴더 강조. 열은 `repeat(auto-fill, minmax(calc(124px × 썸네일 배율), 1fr))`로 사이드바 너비·썸네일 크기 설정에 따라 자동 변경(310px·100%에서 2열)
  - **섬네일 트랙**(`thumbnailTracks`): 가로로 긴 썸네일 카드(`56px × 썸네일 배율`, 제목 크기에 맞춘 최소 높이, 배경 커버 + 어두운 그라데이션 위에 폴더명·곡 수·총 길이) 아래에 폴더의 곡 목록(제목·시간)을 펼쳐 표시합니다. 카드 오른쪽의 별도 `트랙 접기` 버튼은 두지 않으며, **썸네일 카드를 클릭하면 첫 곡 재생 대신 해당 폴더의 트랙 목록을 접기/펼치기**합니다(`aria-expanded` 반영, 클릭 재생 없음). 섹션 헤더의 모든 폴더 접기 버튼도 이 보기에서 활성화되고(리스트형과 동일한 토글), 선택한 보기는 `libraryView`에 저장되어 재시작 후 복원됩니다. 예전 `thumbnail`(섬네일 리스트형) 보기는 제거되었고 해당 설정값은 `thumbnailTracks`로 로드됩니다.
  - **인윈도우 레이아웃 매니저(직접 구현, Dockview 없음)**: 고정 그리드/스테이지를 `DockLayout.svelte` + `lib/layout.ts`의 row/column 트리로 교체. 라이브러리·플레이어·재생목록 3개 패널을 `layout` 트리로 기술하고, 패널 사이 스플리터(`.dock-resizer.row/column`, `role="separator"`, `col-resize`/`row-resize`)를 드래그하면 실시간 미리보기 후 놓을 때 `set_layout`으로 저장(`preset: "custom"`), **두 번 클릭**하면 라이브러리 310px/플레이어 높이 `auto`로 초기화. 스플리터는 `--dock-gap`(14px, ≤940px 10px) 중앙에 위치하고 드래그 중 커서 고정(`pointermove`는 pointerdown과 같은 `pointerId`이면서 왼쪽 버튼이 눌린 `buttons & 1` 이벤트만 반영해 다른 포인터/호버 이동으로 크기가 튀지 않음). 라이브러리 너비 220~560px, 플레이어·재생목록 높이 최소값, 플레이어 leaf는 내용(Now Playing+EQ+Transport) 최소 높이를 보장해 EQ를 열면 자동으로 늘어나고 재생목록이 남는 높이를 차지. 창 너비 변경 시 라이브러리 보기·메이슨리 열 수·반응형 스킨이 즉시 재계산됨
  - **재생목록 최소 너비 560px · 플레이어 잘림 방지**: `requiredWindowWidthForPanel`(`lib/layout.ts`)이 현재 레이아웃 트리에서 플레이어·재생목록까지의 행 분할 고정 형제(라이브러리 등)와 도크 간격·앱 패딩을 합산해 필요한 창 최소 너비를 계산하고, `App.svelte`가 레이아웃·활성 스킨 변경 시 Tauri `setMinSize`로 적용(현재 창이 더 좁으면 `setSize`로 확장). 재생목록은 모든 프리셋에서 가로 560px 이상을 유지하고, 플레이어 스테이지는 `max(560px, 활성 스킨 선언 폭)` 이상을 유지 — 기본 레이아웃·라이브러리 310px에서 Modern/560px 스킨은 900px, 768px Modern Copy는 1120px 미만으로 줄어들지 않으며 플레이어 상단/하단 프리셋에서도 재생목록 560px를 위해 900px를 보장(라이브러리 숨김 등으로 필요 폭이 줄면 기존 최소 860×560까지 허용). 또한 스플리터 드래그 중 `DockLayout`의 `onpreview`가 미리보기 트리를 넘겨 `App.svelte`가 필요한 창 너비만큼 `setSize`로 **드래그 중 실시간 확장**하므로, 재생목록이 560px인 상태에서 라이브러리를 오른쪽으로 늘려도 놓기 전 미리보기 중에도 오른쪽 플레이어/스킨이 잘리지 않음(드래그 중에는 확장만 하고, 놓으면 `set_layout` 커밋과 함께 최소 너비가 갱신됨).
  - **레이아웃 프리셋 메뉴**: Now Playing 상단 바(스킨 모드에서는 우측 상단 오버레이)의 `.layout-btn`(분할 아이콘)을 누르면 네이티브 popover 메뉴(`.layout-menu`)가 떠서 **기본**(라이브러리 왼쪽 · 플레이어 위/재생목록 아래) / **플레이어 상단**(플레이어 전체 너비 · 아래 `[라이브러리][재생목록]`) / **플레이어 상단 · 라이브러리 우측**(플레이어 전체 너비 · 아래 `[재생목록][라이브러리 우측]`) / **플레이어 하단**(아래 플레이어 전체 너비 · 위 `[라이브러리][재생목록]`) / **플레이어 하단 · 라이브러리 우측**(아래 플레이어 전체 너비 · 위 `[재생목록][라이브러리 우측]`) / **라이브러리 오른쪽**(플레이어·재생목록 왼쪽 · 라이브러리 오른쪽) 6개 프리셋(현재 활성 표시, 사용자 지정은 `custom`)과 **기본값으로 초기화**(배치·크기·패널 표시 모두 기본값)를 제공. 플레이어 하단 프리셋은 root column `["fill", playerSize]`로 위 행이 남는 높이를 채우고 플레이어 leaf가 맨 아래에 도킹됨. 프리셋 전환은 현재 숨김 상태와 조정한 라이브러리 너비·플레이어 높이를 유지한 채 배치만 바꾸며, 버튼 재클릭·항목 선택·바깥 클릭·Esc로 닫힘. Odyssey 크롬 테마 적용
  - **레이아웃 저장/마이그레이션**: `settings.json`의 `layout`(`version: 1`, `preset`, `root`)에 분할 구조·px/auto/fill 크기·leaf hidden을 저장. 기존 `libraryWidth`/`libraryHidden`/`playlistHidden`만 있는 설정은 시작 시 기본 트리로 마이그레이션해 즉시 저장하고, 이후에는 버전 있는 트리가 레거시 필드보다 우선. 중복/누락 패널, fill 개수 오류, 크기 개수 불일치, 깊이 초과(8), 버전 불일치는 거부(로드 시 기본 트리 폴백). 숨김 토글은 트리 leaf의 `hidden`을 바꾸고 레거시 `libraryHidden`/`playlistHidden`과 동기화
  - **Modern 플레이어 카드 병합**: Now Playing·이퀄라이저·Transport를 하나의 `.player-card`(1px 테두리/14px 라운드/단일 그라데이션)로 통합 — Now Playing은 자체 테두리/배경 없이 늘어나고 Transport는 카드 하단에 고정(둘 사이 1px 구분선), EQ는 카드 안 중간 섹션(`border-top`만, 배경 톤 분리). 플레이어 패널을 키우면 카드가 슬롯을 채우고 Now Playing 영역이 확장되며 Transport는 하단에 유지됨. 스킨 모드는 기존처럼 스킨 패널 전체(스킨+EQ는 별도 카드)이고 플레이어 패널 leaf·최소 높이·리사이저를 공유
  - 하단 풋터에는 **옵션** 버튼만 두고(기존 `Space` 키 힌트 텍스트 제거), 플러그인·자동 시작·폴더 감시·스킨·업데이트는 모두 옵션 패널로 이동
  - **라이브러리 검색(하단 풋터, 옵션 버튼 왼쪽)**: `.sidebar-foot`의 `.library-search` 입력으로 제목·아티스트·앨범·파일명·상대경로·폴더 라벨/키를 대소문자 구분 없이 다중 단어 AND 검색. 검색 중에는 모든 보기(리스트형/그리드/섬네일 트랙)가 일치 항목만 표시하고 폴더는 자동 펼침, 헤더 `N폴더`·`M/전체곡`이 결과 수로 갱신되며 결과가 없으면 안내를 표시. 지우기 ✕ 버튼·Esc(검색어 지우고 포커스 해제)로 초기화하고 검색 중에는 모든 폴더 접기 버튼이 비활성화됨
  - 브랜드 헤더가 테두리 없는 창의 타이틀 바 역할 — 드래그로 창 이동, 우측 `─`/`✕` 버튼으로 최소화/닫기(닫기는 `종료 시 트레이` 설정에 따라 트레이 숨김 또는 완전 종료)
  - **라이브러리 폴더 순서·접기 토글**: 섹션 헤더 오른쪽의 `.lib-collapse-btn` 아이콘 버튼(플레이리스트의 모든 폴더 접기 아이콘과 동일) — 리스트형과 섬네일 트랙에서 활성화되어 한 번 클릭하면 모든 폴더를 접고(`aria-label="모든 폴더 접기"` → `"모든 폴더 펼치기"`, 화살표 아래쪽), 다시 클릭하면 모두 펼침. 그리드에서는 비활성(툴팁 안내)
  - **라이브러리 폴더/곡 드래그(순서 변경 + 재생목록으로 끌어넣기)**: 리스트형 폴더 헤더(`.dir-head`), 그리드 타일(`.lib-tile`), 섬네일 트랙 카드(`.lib-thumb`)를 포인터로 끌어 라이브러리 안에서 폴더 순서를 바꾸거나 재생목록 패널 위에 놓아 해당 폴더의 모든 곡을 재생목록에 추가합니다(`add_library_paths_to_playlist`, 재생목록에만 append·중복 무시). 라이브러리 곡 행(`.track-btn`, 모든 보기)도 포인터로 끌어 재생목록 패널에 놓으면 그 곡만 재생목록에 추가됩니다. 재생목록 위에 있는 동안 대상 패널에 점선 오버레이(`여기에 놓아 재생목록에 추가`)를 표시하고, 라이브러리 안 드롭은 기존처럼 before/after 인디케이터로 폴더 순서만 바꿉니다(`set_library_folder_order`, `moveLibraryFolder` — 재생목록 큐·`trackOrder`·재생목록 그룹 순서에는 영향 없음). 폴더/곡 드래그 후 클릭(재생·접기)은 억제되고, 라이브러리 안에서 곡 순서 변경은 지원하지 않습니다.
  - **Now Playing 상단 바**: 패널 전체(상단 바·커버·제목/아티스트/파일·스펙트럼)에 `data-tauri-drag-region`을 지정해 Now Playing 영역을 클릭·드래그해도 창 이동 가능. 상단 바 왼쪽은 드래그 영역만 두고(삭제 버튼 없음), 오른쪽에 `─`(최소화)·`✕`(닫기) 버튼만 추가(사이드바 브랜드 헤더의 기존 버튼과 동일 동작). `CoverImage`에 `dragRegion` prop 추가
  - **드래그 영역 더블클릭 최대화/복원 후 드래그 수정**: Tauri 기본 드래그 스크립트 대신 `player.installDragRegions()`가 window 캡처 단계 `mousedown`을 직접 처리 — `detail === 2`만 `toggleMaximize()`(최대화 ↔ 원위치 복원)로 처리하고, 그 외 클릭(`detail` 1·3 이상 포함)은 최대화 상태가 아닐 때 `startDragging()` 실행(최대화 상태의 첫 클릭은 복원 더블클릭을 위해 건너뜀). 이로써 "더블클릭 최대화 → 더블클릭 복원 → 바로 드래그"가 항상 동작(기본 스크립트가 `detail >= 3`을 무시하거나 최대화 중 드래그를 시작해 멈추던 문제 해결). 버튼·입력 등 클릭 가능한 요소는 드래그 영역에서 제외
  - **패널 숨기기/보이기 · 레이아웃 버튼**(`PanelToggles.svelte`): **[라이브러리 숨기기]·[재생목록 숨기기]·[화면 레이아웃]** 아이콘 버튼 3개를 Modern Now Playing 패널 상단 바의 최소화(`─`)·닫기(`✕`) 버튼 왼쪽에 배치. 스킨 모드에서는 같은 컴포넌트를 플레잉 패널(스킨) 오른쪽 위 오버레이(`.stage-toggles .panel-toggles.overlay`, Odyssey 크롬 프리셋에서는 크림/다크 톤)에 표시하며 **하단 중앙 독은 제거**함. 숨기기 버튼을 누르면 레이아웃 트리의 해당 leaf를 숨겨 남은 패널이 그 공간을 채우고(라이브러리 숨김 시 사이드바·스플리터가 사라지고 플레이어/재생목록이 전체 폭 사용), 숨긴 상태의 버튼은 `off` 강조 + `라이브러리 보이기`/`재생목록 보이기` 라벨로 바뀌어 다시 표시 가능. 상태는 `layout` leaf의 `hidden`과 `libraryHidden`/`playlistHidden`에 저장·재시작 복원되며 프리셋을 바꿔도 유지됨. 세 번째 `.layout-btn`은 위 레이아웃 프리셋 메뉴를 연다
- **곡 우클릭 색 변경** (`TrackColorMenu.svelte`): 사이드바 트리 곡과 재생목록의 모든 곡 행(리스트·섬네일 리스트·갤러리/메이슨리 카드)을 **우클릭**하면 커서 위치(화면 안으로 클램프)에 `색 변경` 팝업 표시 — 기본 배경색 + 8색 프리셋(빨강·주황·노랑·초록·청록·파랑·보라·분홍) 스와치와 `직접 선택` 색상 선택기, 현재 색 강조, 바깥 클릭/Esc/✕로 닫기, 우클릭은 재생을 시작하지 않음. 색 선택 시 해당 곡의 바탕색(`--track-bg` → `.track-btn`/`.track-row`/`.tl-row`/`.g-track` 배경)이 즉시 바뀌고 `set_track_color`로 `trackColors`에 저장되어 재시작 후에도 유지(기본 배경색 선택 시 해제). 팝업 하단 구분선 아래에 **`해당 폴더로 가기` 버튼**(폴더 아이콘 + 텍스트, 중립 톤)과 **`삭제` 버튼**(휴지통 아이콘 + `삭제`, 붉은 톤)이 있음 — `해당 폴더로 가기`는 `reveal_in_explorer(path)`로 Windows 탐색기를 열어 곡 파일이 있는 폴더를 열고 파일을 선택(`explorer.exe /select,"..."`, 존재하지 않는 경로는 한국어 오류 반환)하며, `삭제`는 팝업을 닫고 재생목록 곡이면 `promptDeleteTrack`, 라이브러리 곡이면 `promptDeleteLibraryTrack`으로 `삭제 시 확인`/`삭제 시 휴지통으로 이동` 설정을 따르는 확인 창을 띄움(라이브러리 곡의 목록 전용 삭제는 파일·재생목록 유지)
  - **라이브러리 폴더/섬네일 우클릭 메뉴**(`LibraryFolderMenu.svelte`): 리스트형 폴더 헤더, 그리드 타일, 섬네일 트랙 카드를 우클릭하면 커서 위치에 폴더 이름·곡 수와 `삭제` 버튼이 든 팝업을 표시합니다. `삭제 시 확인`이 켜져 있으면 공용 확인 창을 거치고, `삭제 시 휴지통으로 이동`이 꺼져 있으면 파일과 재생목록을 유지한 채 라이브러리에서만 폴더를 숨기며(`delete_library_folder`, `excludedLibraryFolders`), 켜져 있으면 폴더의 곡 파일을 Windows 휴지통으로 이동하고 재생목록의 해당 곡도 제거합니다. 바깥 클릭·Esc·✕로 닫히며 Odyssey/사용자 팔레트 크롬에서도 테마됩니다
  - **색 지정한 곡만 보기** (검색창 왼쪽, 스마트 재생목록 북마크 아이콘 바로 왼쪽의 팔레트 아이콘 `.color-filter-btn`): 토글 시 `trackColors`에 색이 지정된 곡만 모든 보기(리스트·갤러리·메이슨리·섬네일 리스트)에 표시. 검색어와 AND 결합, 헤더 개수 `N/전체`, 색 지정 곡이 없으면 `색을 지정한 곡이 없습니다` 안내, 켜짐 동안 드래그 재정렬 비활성, 토글/검색 변경 시 스크롤 맨 위로
- **삭제 확인 · 휴지통** (`ConfirmDialog.svelte`): 재생목록 곡/폴더 ✕·Now Playing `삭제` 클릭 시 `삭제 시 확인`이 켜져 있으면 공용 확인 창(`role="alertdialog"`, 기본 포커스 = 주 버튼 `삭제`)이 뜸. `삭제 시 휴지통으로 이동`이 꺼져 있으면 `“곡” 곡을 재생목록에서 삭제할까요?` + `파일은 삭제되지 않고 재생목록에서만 제거됩니다.` 안내 후 목록에서만 제거, 켜져 있으면 `“곡” 곡 파일을 삭제할까요?` + `Windows 휴지통으로 이동하며, 휴지통에서 복원할 수 있습니다.` 안내 후 실제 파일을 Windows 휴지통으로 이동. 라이브러리 곡/폴더 삭제(`promptDeleteLibraryTrack`/`promptDeleteLibraryFolder`)는 목록 전용일 때 `…곡을 라이브러리에서 삭제할까요?` + `파일은 삭제되지 않고 라이브러리에서만 제외됩니다. 재생목록은 유지됩니다.` 안내를 표시하고, 휴지통 모드에서는 파일 삭제·재생목록 곡 제거를 안내합니다. `삭제 시 확인`이 꺼져 있으면 확인 없이 휴지통 설정에 따라 바로 삭제. 취소·Esc·바깥 클릭으로 닫기. 옵션의 음악 폴더 ✕는 `음악 폴더 제외` 확인 창(파일은 삭제되지 않음) 후 라이브러리에서만 제외
- **옵션 패널** (`OptionsPanel.svelte`): 사이드바 **옵션** 버튼 → 모달(Esc·바깥 클릭·✕ 닫기)
  - **음악 폴더**: 지정된 소스 폴더 목록(경로·✕ 제거)과 `음악 폴더 추가` 버튼 — 폴더를 지정하면 하위 폴더까지 모든 오디오 파일을 자동으로 읽어 폴더별로 정리(`add_library_paths`는 백그라운드 워커 시작 후 즉시 반환, 라이브러리에만 등록), 현재 곡 수·폴더 수 표시. 소스가 없으면 안내 표시. 스캔 중에는 추가 버튼이 `불러오는 중… N%`로 비활성되고 진행률 카드(`.opt-scan`: 진행률 바·`scanned / total곡`·`스캔 취소`)가 표시됨
  - **환경 설정**: **로그인 시 자동 시작**, **종료 시 트레이**, **삭제 시 확인**, **삭제 시 휴지통으로 이동**, **폴더 변경 감시** 스위치 — 낙관적 반영·실패 시 롤백, 성공 시 토스트. `종료 시 트레이`를 끄면 트레이 아이콘이 제거되고 창 닫기 시 바로 종료, 켜면 창 닫기 시 트레이로 숨김(트레이 "종료"/`Ctrl+Q`로 완전 종료). `삭제 시 확인`(기본 켜짐)은 삭제 전 확인 메시지 표시 여부, `삭제 시 휴지통으로 이동`(기본 꺼짐)은 목록에서만 삭제할지 실제 파일을 Windows 휴지통으로 이동할지 결정
  - **화면 설정**: `라이브러리`·`재생목록` 두 카드에서 각각 **썸네일 크기(60~160%)**, **앨범 제목 크기(10~24px)·색**, **노래 목록 크기(9~22px)·색**을 슬라이더·색상 선택기로 조절(즉시 반영, 90ms 디바운스 후 `set_appearance`로 저장). **슬라이더를 두 번 클릭하면 그 슬라이더만 기본값**(썸네일 100%, 제목 13px, 노래 12.5px)으로 초기화(`resetAppearanceField`), `기본값` 버튼은 두 팬 모두 초기화
  - **설정 저장**: `실행 파일과 같은 폴더에 저장` 스위치 — 켜면 `settings.json`과 `library-index.sqlite3`를 실행 파일이 있는 폴더로 복사해 휴대용으로 사용(현재 저장 폴더 경로·`앱 데이터 폴더`/`실행 파일 폴더` 배지 표시), 끄면 최신 설정·인덱스를 `%APPDATA%\com.momsory.desktop`으로 되돌리고 실행 파일 폴더 사본 제거. 다음 실행부터는 실행 파일 옆 `settings.json` 존재 여부로 자동 판별하며 스킨·플러그인은 계속 앱 데이터 폴더 사용
  - **스킨**: 스킨 드롭다운(Modern(기본) / Odyssey Synth / 사용자 스킨) + `편집`(스킨 메이커 열기)
  - **플러그인 · 업데이트**: `플러그인`(사용/전체 개수 → 플러그인 관리자), `업데이트`(현재 버전 표시 → 업데이트 확인 모달). 옵션에서 다른 패널을 열면 옵션은 닫힘
  - 단축키 안내(`Space`, `Ctrl+Q`, `Esc`)
- **백그라운드 스캔 진행률/취소 표시**: `PlayerState.scanning`이면 사이드바(`불러오는 중… N%` + 진행률 바 + `n / total곡`), 재생목록(`n / total곡 · N%` + 결정적 진행률 바 + **스캔 취소** 버튼), Now Playing(`n / total곡 (N%)`)이 로딩 상태를 표시하고 완료 스냅샷이 오면 실제 목록으로 교체. `scanProgress`가 없으면 인디터미닛 바로 폴백, `player.cancelScan()`은 `cancel_scan` 호출 후 스캔이 끝나면 `스캔을 취소했습니다 (N곡 불러옴)` 토스트 표시
- **자동 업데이트 UI** (`UpdateDialog.svelte`): 옵션 → **업데이트** → 모달에서 `확인 중` / `최신 버전(vX)` / `새 버전 vY 사용 가능`(현재 버전·게시일·릴리스 노트·`지금 설치`) / `다운로드 중`(진행률 바 `role="progressbar"`·`aria-valuenow`·MB) / `설치 프로그램을 실행하는 중` / `완료` / `오류`(한국어 메시지 + `다시 확인`)를 표시. `updater:progress` 이벤트 구독, Esc·✕ 닫기(다운로드·설치 중에는 잠금), 오류 화면에 엔드포인트 설정·`MOMSORY_UPDATER_ENDPOINT` 안내 표시
- **폴더 추가**: 옵션의 "음악 폴더 추가" 버튼(다중 선택, 라이브러리에만 등록) 또는 **창으로 폴더/파일 드래그&드롭** → 포인터가 놓인 패널에 따라 라이브러리(`add_library_paths`: 사이드바·옵션 폴더 목록에만 추가) 또는 재생목록(`add_playlist_paths`: 재생목록에만 추가)에 등록(기존 재생 유지). 드래그 중 오버레이로 대상을 표시
- **Now Playing**: 커버 아트(자동 인식) 또는 회전 바이닐, 메타데이터, 형식 배지, 실시간 스펙트럼 캔버스(기본 바 또는 **활성 시각화 플러그인**)
- **숫자 조절 값 툴팁** (`SliderTooltip.svelte` + `lib/slider-tooltip.svelte.ts`): 볼륨·시크·EQ 밴드·화면 설정·플러그인 파라미터·스킨 Slider/Knob 등 **모든 숫자 조절 컨트롤**을 드래그·휠·키보드·뮤트로 조절할 때 현재 값을 20px 굵은 모노 숫자 말풍선(`.num-tooltip`, `role="tooltip"`)으로 슬라이더 thumb/포인터 근처에 표시(화면 가장자리에서 위/아래/좌/우 자동 배치, 릴리스 후 또는 휠 조절 ~0.9초 뒤 사라짐). 볼륨은 0~100 숫자, 시크는 `m:ss`, EQ는 `+3.5 dB`, 화면 설정은 `120%`/`13px`, 플러그인은 단위 포함 값으로 표시되며 스킨 메이커 창에서도 동작
- **Transport**: 이전/재생·일시정지/다음/정지, 시크, 볼륨(뮤트·**볼륨 슬라이더 위에서 마우스 휠로 1%/노치 조절** — 작은 트랙패드 델타는 100단위로 누적, 스킨 볼륨 슬라이더도 동일; 시크바는 휠 무시), **셔플·반복(off→all→one)·EQ 토글·ReplayGain 전환(끔→트랙 `T`→앨범 `A`)**
- **이퀄라이저 패널**: 10밴드 세로 슬라이더(±12dB, 실시간 반영, 조절 중 `+3.5 dB` 툴팁), 프리셋 8종 + 초기화, ON/OFF
- **재생목록** (루트에 `--pl-title-size/color`, `--pl-track-size/color`, `--pl-thumb-scale` CSS 변수를 설정해 화면 설정을 즉시 반영):
  - **리스트 보기**: **폴더(앨범)별 그룹**으로 표시 — 각 그룹 헤더(`.pl-group`, 38px)에 접기/펼치기 화살표·폴더 아이콘·폴더 제목·`N곡 · 총 길이`를 표시하고 클릭으로 곡 목록을 접기/펼치기(접힘 상태 유지). 폴더 제목과 곡 행(제목·아티스트·앨범)에 앨범 제목/노래 목록의 크기·색 적용, 현재 곡 이퀄라이저 애니메이션
    - **모든 폴더 접기/펼치기 토글 아이콘**: 헤더 오른쪽(검색창 옆)의 폴더+화살표 아이콘 버튼(`.collapse-all-btn`) — **리스트형과 섬네일 리스트형**에서 활성화되어 한 번 클릭하면 모든 폴더 그룹을 접고(`aria-label="모든 폴더 접기"` → `"모든 폴더 펼치기"`, 아이콘 화살표 아래쪽), 한 번 더 클릭하면 모든 폴더를 펼침(다시 `"모든 폴더 접기"`). 다른 보기(갤러리·메이슨리)에서는 비활성(`disabled`, 툴팁 안내)이며 접힘 상태는 리스트형/섬네일 리스트형 사이에서 공유
    - **폴더·곡 드래그 순서 변경(제목 드래그, 핸들 없음)**: `⋮⋮` 핸들을 제거하고 폴더 그룹 제목(`.pl-group-title`)과 곡 제목 영역(`.col-title` — 제목/파일명)을 **포인터로 눌러 5px 이상 이동하면 드래그 시작**(제목 커서 `grab`, before/after 주황 선 인디케이터, 같은 위치의 클릭은 접기/재생으로 유지, 드래그 후 클릭은 억제). 리스트형에서 검색/색 지정 필터가 없을 때만 동작(HTML5 DnD는 Tauri 파일 드롭이 사용하므로 포인터 이벤트로 구현, 낙관적 반영). 폴더는 `move_folder(folderKey, targetKey, after)`로 폴더의 모든 곡을 묶어 이동(폴더 안 곡 순서 유지, 큐를 폴더 순서로 재구성해 `trackOrder` 저장, 현재 곡 인덱스 추적, 셔플/갭리스 재예약), 곡은 `move_track`으로 이동. **재생목록 정렬은 라이브러리 폴더 순서(`libraryFolderOrder`)와 동기화되지 않음**
    - 행 오른쪽 ✕로 **곡 제거**(호버 툴팁은 `삭제`)
    - **가상 스크롤**: 그룹 헤더 38px + 곡 행 46px의 누적 오프셋(`listLayout`)을 계산해 목록이 80곡을 넘으면 화면 창(+overscan 8항목)만 렌더하고 위/아래 스페이서로 전체 높이 유지(고정 스티키 헤더 32px 보정). 그룹을 접으면 전체 높이·창이 즉시 재계산되고, 드래그 재정렬은 포인터 좌표를 그룹 오프셋에 매핑해 가상 목록에서도 동작. 검색 중에는 일치 항목이 있는 그룹을 펼쳐 보여주고, 검색을 지우면 기존 접힘 상태 복원. **보기 방식을 바꾸면(리스트형 ↔ 섬네일 리스트형 포함) 기억 중인 `scrollTop`·`thumbScrollTop`과 DOM 스크롤을 0으로 초기화**해 새로 마운트된 목록이 항상 맨 위 항목부터 보이도록 함(이전 보기의 스크롤 오프셋이 남아 가상 창이 아래쪽만 렌더해 빈 공간처럼 보이던 문제 수정)
  - **고급 검색**(헤더 검색창): 입력한 검색식을 Rust `search_tracks`로 보내 일치하는 **대기열 인덱스**를 받아 모든 보기(리스트형·섬네일 그리드·섬네일 리스트형·메이슨리 그리드)에 적용(입력/대기열 내용 변경 시 재검색, 오래된 응답 무시). 결과 개수 `3/4` 표시, 결과 없음 안내에 검색 문법 힌트 표시
  - **스마트 재생목록**(검색창 왼쪽 북마크 버튼): 저장된 검색식 목록 팝업 — 항목 클릭으로 필터 적용, 현재 검색식을 이름으로 저장(같은 이름 덮어쓰기, 최대 20개), 항목별 삭제. 현재 필터와 같은 검색식은 북마크 강조·이름 입력 자동 채움. Esc·바깥 클릭으로 닫기, 저장/삭제는 토스트와 `smartPlaylists` 상태로 반영
  - **정렬 도구**(헤더): 기준 선택(`제목순`/`아티스트순`/`앨범순`/`시간순`/`파일명순`/`폴더순`) 시 즉시 정렬, ↑/↓ 버튼으로 방향 전환(기준 유지). 현재 곡·재생 상태 유지, 정렬 결과는 토스트로 알리고 순서는 Rust 설정에 저장. 필터 중에도 전체 대기열이 정렬되며 결과 순서도 함께 갱신
  - **갤러리(섬네일 그리드) 보기**: 폴더별 카드 그리드(`minmax(calc(204px × 썸네일 배율), 1fr)`). 카드 커버(자동 인식, 없으면 플레이스홀더), 폴더 제목(`--pl-title-*`), 폴더 내 곡 목록(최대 `12 × 노래 크기 + 8px` 내 스크롤, `--pl-track-*`), 커버 클릭 시 폴더 첫 곡 재생, 카드의 ✕로 **폴더 제거**
  - **메이슨리 그리드 보기**: [react-photo-gallery(column layout)](https://github.com/iceikiru/react-masonry-gallery)의 "가장 짧은 열에 다음 항목 삽입" 방식과 [masonry-snap-grid-layout](https://github.com/khachatryan-dev/masonry-snap-grid-layout)의 JS 메이슨리(고정 최소 열 폭·간격·반응형 열 수·가상화)를 참고한 **가장 짧은 열 우선(shortest-column-first) JS 레이아웃**. 폴더 카드(정사각 커버+곡 수 배지+제목/총 길이/곡 수+**전체 곡 목록** — 내부 스크롤 없이 모든 곡 행 표시, 현재 곡 강조)를 카드 높이 추정치(커버 폭+메타+곡 수×(노래 크기+11)px)로 계산해 매 카드를 현재 가장 낮은 열에 배치. 열 수 = `floor((컨테이너 폭+14)/(236×썸네일 배율+14))` (최소 1열), 컨테이너 폭은 `bind:clientWidth`로 측정해 창 크기·**라이브러리 창 너비 드래그**·썸네일 크기 변경 시 자동 재배치. 헤더에 `N개 폴더 · M열` 표시, 폴더 카드·곡 행은 갤러리와 같은 공용 스니펫(`folderCard`) 사용
  - **섬네일 리스트형 보기(앨범당 사진 한 장)**: 폴더(앨범)별로 **하나의 커버 이미지**(`.tl-album-bg` — 자동 인식 커버, 없으면 CoverImage 폴백)를 앨범 블록 전체 배경으로 깔고, 상단 헤더(접기/펼치기 화살표·폴더 아이콘·폴더 제목 `--pl-title-*` + `N곡 · 총 길이`, `.tl-album-head` 버튼)와 그 아래 **모든 곡 행**이 같은 사진 위에 겹쳐 표시됨(같은 앨범 곡마다 사진이 반복되지 않음). **헤더를 클릭하면 해당 폴더의 곡 행을 접기/펼치기**(`aria-expanded`, 접힘 시 블록 높이가 헤더만큼 줄고 뒤 앨범이 위로 당겨짐, `collapsedGroups` 공유)하며 헤더의 모든 폴더 접기 버튼도 이 보기에서 동작. 행 클릭 재생, 현재 앨범·행 강조, 호버/포커스 시 ✕ 제거. 행 높이 `max(36px, 54px × 썸네일 배율, 노래 크기+24px)`·헤더 `max(34px, 제목 크기+18px)`로 화면 설정에 따라 커지고, 앨범 블록을 캔버스에 절대 배치해 80곡 초과 시 앨범·행 창(+overscan)만 렌더(큰 앨범은 보이는 행만, 배경 사진은 블록 전체를 덮음). 필터 변경 또는 **보기 방식 변경 시 스크롤 맨 위로 초기화**(`thumbScrollTop=0`·DOM scrollTop=0이라 새 보기에서 빈 공간이 생기지 않음)
  - 헤더의 **4개 아이콘 토글**(리스트형 / 섬네일 그리드 / 섬네일 리스트형 / 메이슨리 그리드 — 리스트형·섬네일 그리드 아이콘은 라이브러리와 동일, 선택은 `playlistView` 설정에 저장)
  - **재생목록 제목 메뉴(M3U 저장 / 열기 / M3U 파일 목록)**: 헤더 왼쪽의 `재생목록` 제목(`.pl-title`, `≡ 재생목록` + 곡 수 배지 + `▾`)이 버튼(`aria-haspopup="menu"`)이 되어, 클릭하면 바로 아래에 네이티브 popover 메뉴(`.pl-menu`)가 뜬다. 헤더의 기존 `M3U 저장`/`M3U 열기` 버튼은 제거하고 메뉴 항목으로 이동: **M3U 저장**(현재 재생목록을 M3U 파일로 내보내기, 곡이 없으면 비활성) / **M3U 열기**(M3U 파일을 재생목록에 추가), 아이콘·설명 포함. 각 항목은 기존 `saveM3u()`/`importM3u()`로 네이티브 Tauri 다이얼로그(`M3U로 재생목록 저장`/`M3U 파일 불러오기`)를 열고 메뉴를 닫으며 결과는 토스트로 표시. **저장하거나 연 M3U 파일은 `m3uPaths`에 기억**되어 메뉴 아래 `M3U 파일` 목록(파일명 + 저장 위치, 최근 순, 최대 높이 스크롤)에 표시되며, 항목을 클릭하면 같은 M3U를 재생목록에 추가합니다. 메뉴를 열 때 `sync_m3u_paths`로 파일 존재를 확인해 **저장한 위치에서 사라진 파일은 목록과 설정에서 삭제**하고, 앱 시작 시에도 없는 파일은 정리됩니다. 제목 버튼 재클릭·바깥 클릭·Esc로 닫힘, Odyssey 크롬 테마에서는 크림 배경/잉크 텍스트·구분선으로 표시
- **스킨 선택**: 옵션 패널의 `스킨` 드롭다운 (Modern(기본) / Odyssey Synth / 사용자 스킨) + `편집` 버튼
- **Modern 템플릿 / Modern Copy** (`skins/modern/`, 숨김 id `modern`): 기본 `Modern` 플레이어 카드(768×281, Now Playing + Transport)와 같은 모던 다크 디자인·배치·컨트롤을 선언형 스킨 요소로 구현한 템플릿이며, **Modern(기본)도 동일한 템플릿을 같은 `SkinRenderer`로 렌더링**합니다. 따라서 Modern을 편집해 `Modern Copy`(`modern-copy`)로 저장만 해도(요소/에셋 동일) 디자인·기능이 완전히 같고, 스킨 메이커 미리보기도 같은 템플릿을 자동 배율(zoom-to-fit)로 보여줍니다. 커버가 없을 때 회전 바이닐(`CoverArt.placeholder: "vinyl"`), 상태 점의 재생/일시정지 색(`Image.colorPlaying`/`colorPaused`), 포맷 배지(`track.format` + `Image.visibleWhen: "player.hasTrack"`), JS 시각화/아날로그 VU 슬롯이 기본 Modern과 Modern Copy 양쪽에서 동일하게 표시됩니다. Now Playing 요소는 세로 가운데, 재생 컨트롤은 아래 고정 앵커라 플레이어 바를 아래로 키우거나 위로 줄여도 기본 Modern처럼 내용은 가운데·트랜스포트는 바닥에 유지됩니다(스킨 뷰포트 높이가 flex min-content에 영향을 주지 않도록 해 위로 드래그 축소도 정상 동작). 우상단 `stage-controls`에 `btn-library`·`btn-playlist`·`btn-layout`·`btn-options`(옵션 모달, `ui.openOptions`)과 `btn-minimize`·`btn-close`(창 제어)를 포함하고, 재생 컨트롤은 `prev`·`play`·`next`·`stop`, `btn-shuffle`·`btn-repeat`·`btn-eq`·`btn-rg`·`btn-mute`, `seek`·`volume` 슬라이더로 구성됩니다. (기존 내장 Classic 스킨은 삭제됨)
- **Odyssey Synth 내장 스킨** (`skins/odyssey/`): 첨부된 1970s 아날로그 신시사이저(ARP Odyssey) 패널 이미지에서 영감을 받은 크림·다크브라운 패널 스킨
  - **기본 스킨과 같은 560×236 + 반응형 가로 확장**(`responsive: true`, 기본값) — 세로 높이는 236px로 고정되어 창을 키우거나 라이브러리 창을 줄여도 세로로 늘어나지 않음. 대신 스테이지가 560px보다 넓으면(`skin preview --size 768x236` 등) 패널이 스테이지 폭을 채우도록 가로로 늘어나고, 가운데 `VOICE / PROGRAM`·`ENVELOPE / TRANSPORT` 모듈과 제목·아티스트·앨범·시크바가 가로로 늘어나며 오른쪽 `OUTPUT / VCA`·`MODULATION`·브랜드 스트립과 토글 키(`셔플`·`반복 모드`·`이퀄라이저`)는 오른쪽 가장자리에 고정됨(앵커 규칙). 스테이지가 560px보다 좁아질 때만 가로 스크롤
  - 왼쪽 `PROGRAM DISPLAY`: 커버 아트(다크 스크린 베젤) + 하단 실시간 스펙트럼(18밴드, amber→cream)
  - 가운데 `VOICE / PROGRAM`: 제목·아티스트·앨범·파일명 바인딩 텍스트, 우상단 `SYNTH` 레드 탭
  - `ENVELOPE / TRANSPORT`: 현재/전체 시간, 시크 슬라이더(주황 fill·노랑 thumb), 컬러 키캡 버튼 `이전`(파랑)·`재생/일시정지`(주황, 재생 중엔 붉은 pause 아이콘)·`다음`(파랑)·`정지`(다크), 토글 키 `셔플`(amber)·`반복 모드`(teal)·`이퀄라이저`(coral, EQ 패널 열기; active 표시는 `eqEnabled`)
  - 오른쪽 `OUTPUT / VCA`: 볼륨 슬라이더(LOW/HIGH 라벨), `MOMSORY ANALOG PLAYER` 레드 배지, POWER LED. `MODULATION` 장식 패널: LFO/VCO 세로 패더 2개(amber/red 캡), SYNC/S&H/RING 스위치 장식
  - 하단 다크 스트립: `MOMSORY · ODYSSEY · MODEL 2813` + `momsory / ODYSSEY` 브랜드 이미지. 모든 색·폰트는 테마 토큰만 사용하며 `skin validate`·`skin preview`(560×236, `--size 768x236`)로 검증
  - **스킨 네이티브 창 정리 컨트롤**: 우상단 `stage-controls` 컨테이너(`btn-library`, `btn-playlist`, `btn-layout`)가 앱 오버레이 대신 스킨 요소로 포함되어 Skin Maker에서 `btn-play`처럼 선택·이동·크기·아이콘·동작을 편집할 수 있습니다. 활성 스킨에 `ui.toggleLibrary`·`ui.togglePlaylist`·`ui.openLayout` 세 버튼이 모두 있으면 메인 창의 검은 오버레이 알약은 자동으로 숨겨집니다. `ui.toggleLibrary`/`ui.togglePlaylist`는 패널을 접고 펼치며 `activeWhen`으로 숨김 상태를 강조하고, `ui.openLayout`은 전역 `LayoutMenu` 팝오버를, `ui.openOptions`는 옵션 모달을 엽니다. 이 버튼들이 없는 다른 스킨에는 기존 앱 오버레이가 계속 표시됩니다
  - **스킨의 앱 크롬 테마 선언**: `skins/odyssey/skin.json`의 `"chrome": "odyssey"` — 앱은 활성 스킨 번들의 `chrome`/`chromePalette`/`theme.colors`를 읽어 App 루트에 `data-chrome="odyssey" | "custom" | "default"`와 `--c-*` 팔레트 변수를 설정합니다(`src/lib/chrome.ts` + `src/skin-chrome.css`). `chrome`·`chromePalette`가 없는 새 스킨은 적용 즉시 `theme.colors`에서 자동 유도한 팔레트로 주변 UI가 바뀌며(`data-chrome="custom"`), 플레이어 패널 자체는 스킨 요소가 그립니다
  - **크롬 팔레트 연동 내용** (`src/skin-chrome.css`): `--c-panel`, `--c-panel-alt`, `--c-text`, `--c-muted`, `--c-border`, `--c-control`, `--c-on-control`, `--c-accent`, `--c-accent-alt` 9색 변수와 `color-mix(in srgb, ...)` 파생 색으로 사이드바·재생목록·헤더·행·카드·툴바·검색창·보기 토글·정렬 도구·옵션 모달·삭제 확인 창·곡 우클릭 메뉴·스킨 메뉴/레이아웃 메뉴·토스트·스캔 배너·리사이즈 그립까지 일관되게 테마됩니다. Odyssey 프리셋은 같은 규칙에 내장 팔레트(`#ece6da` 패널 / `#2b2523` 글자 / `#2c2521` 키 / `#d8692c` 오렌지 / `#c8392b` 레드)를 주입해 기존 크림 테마를 유지하고, 자동 유도/사용자 지정 팔레트는 밝은·어두운 스킨 모두 같은 규칙으로 주변 UI를 칠합니다. Modern(`default`)은 기존 다크 크롬 그대로이며, `chrome`이 없는 사용자 스킨은 적용 시 자동 유도 `custom` 테마를 사용합니다
  - **주변 UI 팔레트 표시/적용 예**: 사이드바·재생목록·옵션 카드 배경은 `color-mix(in srgb, var(--c-panel) 45%, var(--c-panel-alt))`, 제목/본문 글자는 `var(--c-text)`, 곡 목록은 팔레트 글자 기반, 보기 토글 활성·강조는 `var(--c-accent)`, 다크 키/버튼·옵션 버튼은 `var(--c-control)` + `var(--c-on-control)`을 사용합니다. 우클릭 지정 배경색 행(`custom-color`)은 밝은 글자(`--c-on-control`)를 유지합니다
- **스킨 렌더러** (`components/skin/`): 활성 스킨이 있으면 Now Playing + Transport 대신 선언형 스킨 패널을 렌더
  - `SkinRenderer`가 요소 트리를 재귀 렌더링(최상위는 절대좌표, `Container`는 자식 좌표의 기준이 되는 `position:absolute` 래퍼 — `clip` 기본 true, `radius`로 둥근 클리핑), `SkinImage`(일반 이미지/단색/9-slice 프레임), `SkinButton`(disabled/누름/hover/alternate 리소스 전환, disabled/active 바인딩), `SkinSlider`(드래그 중 미리보기 후 놓을 때 시크 커밋, 볼륨은 실시간, 드래그·휠·키보드 조절 시 큰 값 툴팁), `SkinKnob`(세로 드래그·휠·키보드, 값 툴팁), `SkinSpectrum`(캔버스), `SkinAnimator`(스프라이트 스트립 rAF 애니메이션, `playWhen` 불리언 바인딩), `CoverArt`
  - **반응형 렌더링**: `SkinRenderer`는 래퍼를 자체 `ResizeObserver`(`content-box` — 스크롤바 표시/숨김에도 콜백)로 측정해 `responsive !== false`(기본 true)이면 루트 폭 = `max(선언 폭, floor(측정 폭) - 안전 여백 1px)`, 루트 높이 = 선언 높이로 `resolvedElements`(tree.ts — 요소를 클론하고 앵커 규칙으로 가로 재배치)를 계산해 렌더. 래퍼는 `flex: none; width: 100%`로 스테이지 가로 폭만 채우고 세로는 선언 높이를 유지해 재생목록이 남는 높이를 가져가며, `overflow-y: hidden`으로 세로 스크롤바를 막고 좁은 창에서는 `overflow-x: auto`로 가로 스크롤. `"responsive": false`인 고정 스킨·편집 캔버스 미리보기·오프라인 프리뷰는 선언 폭 고정
  - **창 이동/최대화 드래그 영역**: `.skin-viewport`에 `data-tauri-drag-region="true"`를 부여해 스킨 패널 위 비대화 영역(상단 여백·배경·텍스트·커버 등)을 드래그하면 창이 이동하고 더블클릭하면 최대화/복원(`installDragRegions` 캡처 핸들러). 버튼(`<button>`)과 슬라이더(`role="slider"` + `data-tauri-drag-region="false"`)는 클릭 가능 요소로 제외되어 드래그를 시작하지 않음
  - 바인딩 평가·액션 실행·토큰 해석은 `src/lib/skin/runtime.ts`, 트리 탐색·절대좌표·앵커 재배치(`anchoredRect`, `resizeChildren`, `resolvedElements`, `clampTree`, `flattenTree`)는 `src/lib/skin/tree.ts` (Rust `layout.rs`와 동일 규칙)
  - **전역 레이아웃 메뉴**: `LayoutMenu.svelte`가 `player.layoutMenuRequest`를 받아 모든 스킨·Modern 상단 바·스킨 네이티브 `btn-layout`에서 같은 프리셋 팝오버를 엽니다(`ui.openLayout` 액션은 클릭 좌표를 전달)
- **스킨 메이커** (`components/skin/SkinEditor.svelte` + `SkinEditorWindow.svelte`): 옵션 → 스킨 → **편집** 버튼으로 **별도 `skin-editor` Tauri 창**을 열고, 메인 창은 활성 스킨과 주변 UI를 그대로 표시합니다. 편집기에서 팔레트·크롬 테마를 바꾸면 `skin-editor:palette` 이벤트로 메인 창 주변 UI에 **실시간 미리보기**가 적용되고, 저장하지 않고 창을 닫으면 미리보기가 해제되어 저장된 스킨 색으로 돌아갑니다. 저장 시 `skin-editor:saved`로 메인 창이 새 번들을 다시 불러옵니다. 별도 창 생성이 실패하면 기존처럼 메인 창 안의 전체 화면 편집기로 폴백합니다.
  - **Undo/Redo**: 헤더 ↶/↷ 버튼, `Ctrl+Z` / `Ctrl+Shift+Z` / `Ctrl+Y` (텍스트 입력 중에는 네이티브 동작 유지). 최대 50단계 스냅샷(스킨+에셋+선택 요소), 드래그/리사이즈는 한 제스처당 1회 기록, 다른 스킨을 불러오면 이력 초기화
  - 중앙 캔버스: 현재 편집 중인 스킨을 실제 `SkinRenderer`로 실시간 미리보기(inert) + 요소 트리의 모든 요소를 절대좌표로 덮는 선택/이동/크기조절 오버레이(중첩 요소는 부모 위치를 더해 표시), 줌 50~150%
  - 요소 선택: 캔버스 클릭 또는 레이어 목록. 드래그로 이동, 오른쪽 아래 핸들로 크기 조절(부모 컨테이너/스킨 경계 자동 클램프). 중첩 요소는 부모 기준 로컬 좌표로 편집
  - **컨테이너로 이동(인스펙터 + 캔버스 드래그)**: 인스펙터 셀렉트로 최상위(스킨) 또는 다른 컨테이너로 이동(자기 자신·하위 컨테이너는 대상에서 제외). 캔버스에서 요소를 끌어 **다른 컨테이너(포인터 아래 가장 깊은 컨테이너) 위에 놓으면 그 안으로 이동** — 드래그 중 대상 컨테이너를 청록색으로 강조하고 툴바에 `놓으면 '<id>' 컨테이너로 이동` 칩을 표시하며, 자기 부모 컨테이너나 빈 최상위 위에서는 재부모화하지 않아 일반 이동이 안전. 이동은 절대 위치를 유지한 채 새 부모 로컬 좌표로 변환하고 경계 안으로 클램프, 컨테이너를 옮기면 자식도 함께 이동. 드래그+드롭은 **Undo 1회**로 원래 부모·위치 복원(`pointercancel`은 재부모화 없이 취소)
  - **컨테이너 템플릿(내장 + 사용자 정의·심볼)**: 레이어 패널의 템플릿 셀렉트 + `+ 템플릿` 버튼으로 미리 구성된 컨테이너를 선택한 컨테이너(없으면 최상위) 중앙에 추가 — 내장 `track-card`(커버+제목+아티스트 260×76), `mini-player`(커버+제목+아티스트+볼륨 300×64), `seek-bar`(시크 슬라이더+현재/전체 시간 300×40), `cover-frame`(둥근 커버 프레임 140×140). 현재 스킨에 존재하는 테마 토큰만 참조하고 새 id를 발급하며, 부모가 작으면 컨테이너를 클램프한 뒤 자식 rect를 앵커 규칙으로 재배치. 추가 1회도 Undo 1단계
  - **사용자 템플릿 저장/삭제(심볼)**: 컨테이너를 선택하고 `컨테이너를 템플릿으로 저장` → 인라인 이름 입력(기본값=컨테이너 id, 최대 40자, Enter 저장·Esc 취소)으로 `save_custom_template` 호출·설정 저장. 템플릿 셀렉트에 `사용자 템플릿 (심볼)` 그룹(`★ 이름`, 값 `custom:<이름>`)으로 표시되고, 삽입 시 **전체 하위 트리를 복제**해 모든 id를 새로 발급(`<id>-copy`)하고 대상 스킨에 없는 색/폰트 토큰은 존재하는 토큰으로 리매핑(토큰이 없으면 해당 참조 제거)한다. 사용자 템플릿을 선택하면 나타나는 `템플릿 삭제` 버튼으로 `delete_custom_template` 호출(선택은 `track-card`로 복귀). 두 동작 모두 캔버스 하단 상태 노트로 결과 표시
  - 요소 추가/삭제/복제/앞뒤 순서 변경(형제 사이). **컨테이너를 선택했거나 그 자식을 선택한 상태에서 추가하면 해당 컨테이너 안에** 들어가고, 아니면 최상위에 추가. 컨테이너 복제 시 하위 id를 모두 새로 발급
  - **컨테이너 크기 조절/스킨 크기 변경 시 앵커 재배치**: 컨테이너 핸들·W/H 입력·스킨 너비/높이를 바꾸면 자식들의 `anchor` 규칙(고정·이동·늘이기·가운데)으로 재배치하고 경계 안으로 클램프(드래그 중에는 시작 시점 스냅샷에서 매번 계산해 누적 오차 없음)
  - 요소별 속성 편집(타입별 폼: 바인딩·액션·리소스·상태 조건·스타일 토큰·수치). 모든 요소에 **앵커 버튼(왼쪽/위/오른쪽/아래)** + 현재 규칙 요약, 선택 요소의 부모 컨테이너 배지·기준 좌표 표시. **Text 요소**(`title`, `time-total`, `txt-display`, `txt-transport` 등)는 폰트 토큰과 함께 **글자 크기(px, 4~200, 비우면 토큰 크기)**·**색상 직접 지정(color picker, 토큰 대신 이 요소만 리터럴 색)**·색상 토큰(`(기본)`/토큰/`직접 지정 (#rrggbb)`)을 편집할 수 있어 선택한 요소만 크게/다른 색으로 바꿀 수 있습니다. `Container`는 `clip`·`radius`·자식 수 표시. `Animator`(스트립/프레임 수/FPS/재생 조건/반복), 버튼 비활성 리소스, Image 9-slice 인셋(L/T/R/B) 포함
  - 레이어 목록은 트리를 그려지는 순서의 역순(앞이 위)으로 표시하며, 컨테이너 자식은 깊이만큼 들여쓰기
  - 스킨 정보(id/이름/작성자/설명/크기, **스테이지에 맞춰 늘리기(responsive)** 체크박스 — 기본 켜짐(true 생략), 끄면 `responsive: false`로 저장해 선언 크기 고정. 켜면 스테이지 폭에 맞춰 가로로 늘어나고 앵커로 재배치되며 세로 높이는 선언 크기 유지, 편집 캔버스·오프라인 프리뷰는 선언 크기 유지. **앱 크롬 테마** 셀렉트(`자동 (스킨 색에서 유도)` / `기본 (다크)` / `Odyssey (크림 페이퍼)` / `사용자 지정 (팔레트)`)로 주변 UI 분위기를 선택하고, **주변 UI 색 팔레트** 9색(패널·보조 패널·글자·보조 글자·테두리·버튼/키·버튼 글자·강조·강조 2)을 색상 선택기로 보여줍니다. 자동 모드에서는 `theme.colors`에서 유도한 값이 실시간 표시되고, 색을 하나라도 바꾸면 `사용자 지정`으로 저장되며 `자동 유도로 초기화` 버튼으로 되돌립니다. 저장·적용 시 주변 UI(라이브러리·재생목록·옵션·다이얼로그·메뉴)에 즉시 반영됩니다), 테마 색상·폰트 토큰 추가/수정/삭제, 리소스 추가(이미지 파일 선택 → data URL)/삭제, 리소스 목록 **썸네일 미리보기**(data URL 이미지, 없으면 `?`)
  - "스킨 불러오기"(기존 사용자 스킨 편집 / 내장 스킨은 자동 복사), "템플릿으로 새로 만들기", **`저장 후 종료`**(Rust 검증 → 저장 → 활성화 → 편집기 창 닫기, 오류는 편집기 상단 배너에 표시). 이미 존재하는 사용자 스킨이나 내장 스킨·예약 id를 편집 중이면 원본을 덮어쓰지 않고 **다른 이름·id의 복사본으로 저장**합니다(예: `E2E Editor Skin` → `E2E Editor Skin Copy` / `e2e-editor-skin-copy`, 다시 저장하면 `... Copy 2`). **활성 스킨을 편집해 저장해도 메인 렌더러가 즉시 새 번들로 갱신**
- **플러그인 관리자** (`components/PluginPanel.svelte`): 옵션 → **플러그인** 엔트리(사용/전체 개수 표시) → 모달
  - 플러그인 목록(이름·버전·내장/사용자·DSP/VIS 배지·설명·id·작성자), 스위치로 활성화/비활성화(즉시 반영, 설정 저장)
  - **DSP 파라미터 슬라이더**: 매니페스트 파라미터를 모달 안에서 실시간 조절(낙관적 UI + 60ms 디바운스, 값은 Rust 설정에 저장)
  - 시각화 플러그인은 스위치 ON 시 활성 시각화로 교체(다른 시각화 자동 해제), OFF면 기본 스펙트럼으로 복귀
  - 활성화 시 wasmtime 로드·ABI 검증 실패하면 오류 배너 표시, 하단에 사용자 플러그인 경로와 샌드박스 설명
- **시각화 플러그인 호스트** (`VisualizerHost.svelte` / `VisualizerCanvas.svelte`)
  - 활성 시각화가 있으면 Now Playing 스펙트럼 자리를 대체, 없으면 기존 캔버스 바 렌더
  - 플러그인 JS를 **전용 Web Worker**(Blob URL)에서 실행: DOM/`window`/Tauri IPC 접근 불가. 워커는 30fps로 `bars`/`time`/`width`를 받아 **Canvas 명령 배열**(`rect`, `vgradient`, `circle`, `ring`, `line`, `polyline`, `text`)만 반환하고 메인 스레드가 검증·실행
  - 워커 생성 실패・런타임 오류(첫 오류 시 통지) · 800ms 응답 타임아웃 시 **기본 스펙트럼으로 자동 폴백**
- 위치 보간: Rust 앵커 + `requestAnimationFrame` 로컬 시계
- `Space`: 재생/일시정지 (창이 보일 때)
- `Ctrl+Q`: 앱 완전 종료 (트레이 메뉴 "종료"와 동일, 창 상태 저장 후 종료)
- **시스템 통합**: `종료 시 트레이`가 켜져 있으면 트레이 상주(창 닫기는 숨김) — 끄면 트레이 아이콘 제거 후 창 닫기 시 완전 종료, 테두리 없는 창(브랜드 헤더 커스텀 최소화·닫기·드래그 영역), Windows SMTC 미디어 오버레이·하드웨어 미디어 키, 단일 인스턴스, 창 크기/위치 복원

## 스킨 만들기

포맷 예시는 `skins/modern/skin.json`, 반응형·9-slice·컬러 패널 예시는 `skins/odyssey/skin.json`, 스키마 카탈로그는 아래 명령으로 확인:

```powershell
target\debug\skin.exe inspect
target\debug\skin.exe init my-skin            # Modern 템플릿 복사로 시작
# my-skin\skin.json 수정 (id를 폴더 이름과 동일하게)
target\debug\skin.exe validate my-skin
target\debug\skin.exe fmt my-skin
target\debug\skin.exe preview my-skin            # my-skin\my-skin-preview.png 생성
target\debug\skin.exe preview skins\modern --out preview.png --scale 2
target\debug\skin.exe preview my-skin --size 760x300 --out wide.png   # 앵커 재배치 확인
target\debug\skin.exe preview my-skin --state paused --frame 3 --out paused.png
target\debug\skin.exe preview my-skin --title "Custom Track" --artist "Test Artist" --album "Test Album" `
  --duration 4:00 --position 2:05 --volume 0.3 --state paused --out custom.png   # 커스텀 픽스처
```

**Container / 앵커 예시** (자세한 규칙은 `skin inspect`의 `conventions.anchor`·`widgets.Container`):

```json
{
  "type": "Container", "id": "transport", "rect": [24, 132, 480, 56],
  "anchor": ["left", "bottom", "right"], "radius": 12, "clip": true,
  "children": [
    { "type": "Image", "id": "transport-bg", "rect": [0, 0, 480, 56], "color": "raised",
      "anchor": ["left", "top", "right", "bottom"] },
    { "type": "Button", "id": "play", "rect": [216, 4, 48, 48], "resource": "play",
      "action": "player.togglePlay", "anchor": [] },
    { "type": "Button", "id": "next", "rect": [420, 10, 36, 36], "resource": "next",
      "action": "player.next", "anchor": ["right", "top"] }
  ]
}
```

위 컨테이너의 폭을 680으로 늘리면: `transport-bg`는 가로로 늘어나고(왼쪽+오른쪽), `play`는 가운데 유지(`[]`), `next`는 오른쪽 끝에서 24px 간격을 유지한 채 함께 이동합니다.

사용자 스킨 설치 위치: **실행 파일과 같은 폴더의 `skins\<id>\skin.json` + `assets/`** (폴더 이름 = skin id).
다음 실행부터 사이드바 스킨 목록에 나타납니다. (잘못된 스킨은 목록에서 조용히 제외되며, `skin validate`로 이유를 확인)

**앱 안에서 만들기**: 옵션 → 스킨 → **편집** → 별도 스킨 메이커 창.
- 내장/사용자 스킨 불러오기(내장은 `*-copy` id로 복사), 또는 템플릿으로 새로 만들기. **Modern(기본)** 스킨을 편집하면 숨김 Modern 템플릿(`modern`)을 바탕으로 `Modern Copy` / `modern-copy` 초안이 열리고(이미 있으면 `Modern Copy 2`…), 저장 시 사용자 스킨으로 저장됩니다
- 캔버스에서 요소 끌어 이동·모서리 핸들로 크기 조절, 레이어 추가/삭제/복제/순서 변경
- **다른 컨테이너 위에 끌어다 놓으면 그 안으로 이동**(대상 강조·툴바 칩 표시, Undo 1회로 원복) 또는 인스펙터의 `컨테이너로 이동` 셀렉트 사용
- `Container` 추가 → 선택한 뒤 `+ 추가`로 자식을 넣고, 오른쪽 **앵커** 버튼으로 고정·늘이기·가운데 규칙 설정
- 레이어 패널의 **컨테이너 템플릿**(`트랙 정보 카드` / `미니 플레이어 바` / `진행 바 + 시간` / `커버 프레임`)을 선택한 컨테이너나 최상위에 추가
- 스킨 너비/높이를 바꾸면 최상위 요소와 중첩 컨테이너 자식이 앵커 규칙대로 즉시 재배치
- 스킨 정보의 **스테이지에 맞춰 늘리기(가로·세로 responsive)** 를 켜면 메인 화면에서 스테이지 폭과 세로 여유 공간에 맞춰 늘어남(앵커 규칙 적용, 선언 크기 미만으로 줄지 않음)
- 리소스 목록에서 이미지 **썸네일** 확인, 요소 추가 시 선택한 컨테이너 안에 들어감
- 오른쪽에서 선택 요소 속성, 스킨 정보·테마 토큰·리소스 이미지 편집
- **저장 후 종료** → Rust가 검증 후 `<실행 파일 폴더>/skins/<id>/`에 저장하고 즉시 활성화한 뒤 편집기 창을 닫습니다(메인 화면은 저장 전부터 실시간 미리보기, 저장 후 새 번들로 갱신). 이미 있는 스킨·내장 스킨은 원본을 그대로 두고 다른 이름·id의 복사본으로 저장됩니다
- 옵션 → 스킨의 **삭제** 버튼(내장 스킨은 비활성) → 확인 창 → 사용자 스킨 폴더를 Windows 휴지통으로 이동하고 목록에서 제거하며, 활성 스킨이었으면 Modern(기본)으로 폴백

## 프로젝트 구조

```
momsory/
├─ Cargo.toml                  # Rust workspace
├─ package.json / vite.config.ts / svelte.config.js / tsconfig.json
├─ crates/
│  ├─ audio-core/              # 디코딩·리샘플·EQ·스펙트럼·ReplayGain·갭리스·출력 (Tauri 비의존)
│  │  ├─ src/{lib,engine,resampler,eq,spectrum,replaygain}.rs
│  │  └─ tests/playback.rs     # 재생/시크/EQ/스펙트럼/플러그인/갭리스 E2E
│  ├─ app-core/                # 재생 상태, 대기열, 스캔/커버, SQLite 메타데이터 인덱스, 모드, EQ, 스킨 로딩, 설정
│  │  ├─ src/{lib,index,search,skins}.rs
│  │  └─ tests/app_core.rs     # 폴더/커버/재생/관리/M3U/스킨 로딩/인덱스/증분 스캔/정렬·검색 검증
│  ├─ skin-core/               # 스킨 포맷 v1 모델·검증·앵커 레이아웃·카탈로그·포매터·프리뷰·내장 데모
│  │  ├─ src/{lib,model,validate,layout,builtin,preview}.rs
│  │  └─ src/bin/skin.rs       # `skin` CLI (inspect/validate/fmt/preview/init)
│  └─ plugin-host/             # wasmtime 기반 WASM DSP 호스트 (ABI v1, 샌드박스)
│     └─ src/lib.rs
├─ momsory-gpui/               # GPUI 네이티브 프로토타입 (Tauri/Svelte 대체 검증용 별도 바이너리, `cargo run -p momsory-gpui -- <음악폴더>`; 자세한 내용은 `crates/momsory-gpui/README.md`)
├─ plugins/
│  ├─ example-dsp/             # 내장 예제 DSP (plugin.json + 컴파일된 plugin.wasm)
│  ├─ example-visualizer/      # 내장 예제 시각화 (plugin.json + visualizer.js)
│  ├─ album-cover-finder/      # 내장 액션 플러그인 (plugin.json: action cover-finder, 우클릭 '커버 찾기')
│  └─ vumeter/                 # 내장 아날로그 VU 미터 플러그인 (plugin.json + meter1.zip, meter2.zip 스킨; 압축 해제 없이 읽음)
├─ plugins-src/example-dsp/    # 예제 DSP 소스 (독립 crate, wasm32 타깃으로 빌드)
├─ skins/modern/               # 숨김 Modern 템플릿 (Modern 기본 플레이어의 선언형 구현, 768×281, responsive 가로·세로 확장, chrome: default, SVG 22개, Modern(기본)과 Modern Copy가 같은 템플릿을 렌더링)
├─ skins/odyssey/              # 내장 Odyssey Synth 스킨 (560×236, responsive 가로 확장, chrome: odyssey, SVG 16개, 앱에 임베드)
├─ src-tauri/                  # Tauri 2 앱 (커맨드/호스트 루프/트레이/SMTC/폴더 감시/자동 업데이터/자동 시작·단일 인스턴스·창 상태)
│  └─ src/{lib,watcher,smtc,updater}.rs
├─ src/                        # Svelte 5
│  ├─ App.svelte               # data-skin={activeSkin}
│  ├─ skin-chrome.css          # 주변 UI 팔레트 CSS(data-chrome odyssey/custom + --c-* 9색 변수 → 사이드바·재생목록·옵션·확인창·메뉴·토스트)
│  ├─ lib/chrome.ts             # 스킨 theme.colors에서 주변 UI 팔레트 자동 유도 / chromePalette 해석 / --c-* 인라인 변수
│  ├─ lib/{ipc/{types,api}.ts, player.svelte.ts, covers.ts, eq-presets.ts, format.ts}
│  ├─ lib/skin/{types.ts, runtime.ts, tree.ts, catalog.ts}
│  └─ components/
│     ├─ Sidebar.svelte        # 커스텀 타이틀 바(드래그·최소화·닫기), 라이브러리 3개 보기(섬네일 트랙 포함), 폴더/곡 → 재생목록 드래그, 옵션 버튼
│     ├─ OptionsPanel.svelte   # 옵션 모달(음악 폴더·환경 설정(종료 시 트레이·삭제 시 확인·삭제 시 휴지통으로 이동)·화면 설정(슬라이더 더블클릭 초기화)·설정 저장·스킨·플러그인·업데이트)
│     ├─ TrackColorMenu.svelte # 곡 우클릭 팝업(색상 프리셋·직접 선택 + 폴더 열기 + 활성 액션 플러그인 '커버 찾기' + 삭제 버튼 — 라이브러리/재생목록 삭제 분기)
│     ├─ LibraryFolderMenu.svelte # 라이브러리 폴더/섬네일 우클릭 팝업(폴더 이름·곡 수 + 삭제 버튼)
│     ├─ ConfirmDialog.svelte  # 공용 확인 창(확인 메시지·Esc/바깥 클릭 취소, 휴지통 안내는 삭제 모드에 따라 표시)
│     ├─ NowPlaying.svelte     # 커버/바이닐, 메타, 스펙트럼 + 상단 드래그 바(오른쪽 최소화/닫기)
│     ├─ Equalizer.svelte      # 10밴드 EQ 패널
│     ├─ Transport.svelte      # 재생 제어 + 모드 + 볼륨
│     ├─ Playlist.svelte       # 리스트/갤러리/썸네일 리스트/메이슨리 뷰 + 곡 우클릭 색상 연결
│     ├─ CoverImage.svelte     # 커버 로더(Blob URL 캐시)
│     ├─ Spectrum.svelte       # 캔버스 스펙트럼 렌더(기본)
│     ├─ VisualizerHost.svelte # 활성 시각화 플러그인 ↔ 기본 스펙트럼 폴백
│     ├─ VisualizerCanvas.svelte # Worker + Canvas 명령 실행기
│     ├─ PluginPanel.svelte    # 플러그인 관리 모달(파라미터 슬라이더·시각화 선택)
│     ├─ UpdateDialog.svelte   # 자동 업데이트 확인·다운로드 진행률·설치 모달
│     └─ skin/{SkinRenderer,SkinImage,SkinButton,SkinSlider,SkinKnob,SkinSpectrum,SkinVuMeter,SkinAnimator,SkinEditor}.svelte
├─ .github/workflows/release.yml  # v* 태그 → GPUI 릴리스 빌드·설치본/포터블 zip·서명·latest.json 생성·GitHub Release 게시
├─ scripts/gen-icons.mjs       # 의존성 없이 PNG/ICO 아이콘 생성
├─ scripts/build-release.ps1   # GPUI 로컬 릴리스 빌드 (설치본·포터블 zip, 키가 있으면 서명·latest.json까지)
├─ scripts/build-gpui-installer.ps1 + gpui-installer.nsi # GPUI NSIS 설치본 빌드
├─ scripts/package-portable-gpui.ps1 # GPUI 포터블 zip 패키징
├─ scripts/sign-plugin.ps1     # 플러그인 ZIP minisign 서명 (마켓 게시용, 버전 바인딩)
├─ scripts/make-latest-json.ps1 # 설치본 + .sig로 latest.json 매니페스트 생성
├─ keys/                       # (gitignore) minisign 서명 키 쌍 — 배포 시 안전하게 보관
└─ src-tauri/icons/            # (GPUI exe·설치본 아이콘으로도 사용)
```

## 실행 / 검증

v0.1.7부터 공개 릴리스는 **네이티브 GPUI 앱**(`crates/momsory-gpui`, 실행 파일 `momsory-gpui.exe`)입니다. (Tauri 앱 소스와 문서는 레거시로 남아 있습니다.)

```powershell
cd "G:\Default Project\momsory"
cargo run -p momsory-gpui                          # 개발 실행
cargo build -p momsory-gpui                        # target\debug\momsory-gpui.exe
cargo test --workspace                             # 전체 테스트
```

릴리스 빌드 (GPUI exe → NSIS 설치본 + 포터블 zip, 서명 키가 있으면 `.sig` + `latest.json`까지):

```powershell
# 서명 없이 설치본 + 포터블 zip만:
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build-release.ps1 -SkipSign
# 서명까지 (키: -KeyPath 또는 keys\momsory.key, 암호: -Password 또는 $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD):
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build-release.ps1 -Password "<키 암호>"
# 결과물 (target\release\):
#   momsory-gpui.exe                            (GPUI 실행 파일, 아이콘·버전 리소스 포함)
#   momsory_0.1.7_portable_x64.zip              (exe + 빈 settings.json + README.txt)
#   momsory_0.1.7_x64-setup.exe                 (NSIS 설치본)
#   momsory_0.1.7_x64-setup.exe.sig             (서명 시)
#   latest.json                                 (서명 시)
```

- **포터블 릴리스**(`scripts\package-portable-gpui.ps1`): `momsory-gpui.exe` 옆에 빈 `settings.json`을 두면 앱이 자동으로 실행 파일 폴더 저장 모드로 시작합니다(`settings.json`·`library-index.sqlite3`·`themes/`가 실행 파일과 같은 폴더에 저장, 플러그인·스킨 기본 폴더는 `%LOCALAPPDATA%\momsory-gpui` 유지). zip에는 `settings.json`·`README.txt`가 함께 들어갑니다.
- **설치본**(`scripts\build-gpui-installer.ps1` + `scripts\gpui-installer.nsi`): 사용자별 설치 `%LOCALAPPDATA%\Programs\momsory-gpui`, `/S`(무음)·`/D=<폴더>`·`/P`(패시브=무음)·`/UPDATE`(등록된 설치 폴더에 덮어쓰기, 바로가기 유지, `/P /UPDATE` 시 앱 재실행). 시작메뉴·바탕화면 바로가기, 언인스톨러·제거 레지스트리 등록. `makensis.exe`가 필요하며 PATH·`%LOCALAPPDATA%\tauri\NSIS-*`·`Program Files\NSIS`에서 찾습니다. GPUI exe는 `crates/momsory-gpui/build.rs`가 `src-tauri/icons/icon.ico`와 workspace 버전 기반 VERSIONINFO를 심습니다.

> 기본값(`종료 시 트레이` 켜짐)에서는 트레이 상주 앱이라 창을 닫아도 프로세스가 남습니다. 완전히 종료하려면 트레이 아이콘 우클릭 → **종료** 또는 `Ctrl+Q`. 옵션에서 `종료 시 트레이`를 끄면 트레이 아이콘이 사라지고 창 닫기 시 바로 종료됩니다.

### 자동 업데이터 배포

- **서명 키**: `keys\momsory.key`(비밀, `.gitignore` 처리) + `keys\momsory.key.pub`. 공개 키는 GPUI 업데이터(`crates/momsory-gpui/src/updater.rs`의 `DEFAULT_PUBKEY_B64`)와 `src-tauri/tauri.conf.json`의 `plugins.updater.pubkey`에 함께 들어 있습니다. 키를 잃으면 새 버전을 서명할 수 없고(기존 설치본은 새 키를 신뢰하지 않음), 키가 유출되면 누구나 업데이트를 서명할 수 있으니 배포 시 키 파일은 안전한 곳에 보관하세요. 키를 교체하려면 `npm.cmd run tauri -- signer generate --ci -w <새 키>` 후 `.key.pub` 내용을 `DEFAULT_PUBKEY_B64`(base64)와 `pubkey`에 넣고 앱을 다시 배포해야 합니다(기존 설치본은 자동 업데이트 불가 → 재설치).
- **버전 올리기**: `Cargo.toml` 워크스페이스 버전(GPUI exe 버전 리소스·업데이터 `CURRENT_VERSION`), `src-tauri/tauri.conf.json`의 `version`(워크플로 태그 검증용), `package.json`/`package-lock.json`을 함께 올립니다(예: `0.1.7`).
- **빌드**: `scripts\build-release.ps1` → `target\release\momsory_<버전>_x64-setup.exe` + `.exe.sig` + `latest.json`(+ 포터블 zip) 생성. 서명은 `tauri signer sign --app-version <버전>`으로 수행되어 trusted comment에 `version:<버전>`이 들어가고(업데이터의 서명 버전 바인딩과 일치), 설치본은 표준 NSIS 설치기(`/P /UPDATE` 패시브 업데이트 지원)입니다.
- **매니페스트**(`latest.json`) 예:

```json
{
  "version": "0.1.7",
  "notes": "release: v0.1.7\n…",
  "pub_date": "2026-12-30T05:44:55Z",
  "platforms": {
    "windows-x86_64": {
      "signature": "<momsory_0.1.7_x64-setup.exe.sig 파일의 내용 전체>",
      "url": "https://github.com/zagk/momsory/releases/download/v0.1.7/momsory_0.1.7_x64-setup.exe"
    }
  }
}
```

  `signature`에는 `.exe.sig` 파일 내용(한 줄 base64 문자열)을 그대로 넣습니다. 플랫폼 키는 `windows-x86_64`이며, 서명 trusted comment의 `version:`이 매니페스트 `version`과 다르면 업데이터가 거부합니다.
- **호스팅**: 설치 `.exe`(서명 대상)와 `latest.json`을 GitHub Releases에 업로드합니다. GPUI 업데이터의 기본 엔드포인트는 `https://github.com/zagk/momsory/releases/latest/download/latest.json`(`crates/momsory-gpui/src/updater.rs`의 `DEFAULT_ENDPOINT`)이며, 다른 저장소/포크에서는 상수와 서명 키를 함께 교체해야 합니다.
- **테스트/사내 미러**: `MOMSORY_UPDATER_ENDPOINT` 환경 변수(쉼표 구분 URL 목록)로 엔드포인트를 덮어쓸 수 있고, `MOMSORY_UPDATER_PUBKEY`로 공개 키를, `MOMSORY_UPDATER_REQUIRE_SIGNED_VERSION=1`로 서명의 `version:` 필수 여부를 바꿀 수 있습니다. GPUI 업데이터는 http/https를 모두 허용합니다(로컬 HTTP 테스트 가능).
- **앱에서**: **옵션 → 업데이트** → 확인 → 새 버전이면 `다운로드 & 검증` → 서명 검증 후 `설치 시작` → NSIS 설치기가 `/P /UPDATE`로 GPUI를 제자리 업데이트하고 앱을 재실행합니다.
- **GitHub Actions 자동 릴리스** (`.github/workflows/release.yml`): `v*` 태그 푸시(또는 수동 `workflow_dispatch`) 시 Windows 러너에서
  1. 태그와 `src-tauri/tauri.conf.json`의 `version` 일치 검증,
  2. `cargo build --release -p momsory-gpui` (아이콘·버전 리소스가 심긴 GPUI exe 빌드),
  3. `scripts/package-portable-gpui.ps1`로 포터블 zip(`momsory_<버전>_portable_x64.zip`) 생성,
  4. NSIS 확보(없으면 Chocolatey로 설치) 후 `scripts/build-gpui-installer.ps1`로 설치본(`momsory_<버전>_x64-setup.exe`) 생성,
  5. `npm ci`의 Tauri CLI `signer sign --app-version <버전>`으로 설치본을 minisign 서명(`.exe.sig`),
  6. `scripts/make-latest-json.ps1`로 `latest.json` 생성(커밋 메시지를 릴리스 노트로 사용),
  7. `gh release create`로 설치 exe·`.exe.sig`·`latest.json`·포터블 zip을 정식 릴리스로 게시(→ `latest` 대상).
  - 저장소 Settings → Secrets and variables → Actions에 `TAURI_SIGNING_PRIVATE_KEY`(키 파일 내용)와 `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`를 등록해야 합니다. (이 저장소에는 `TAURI_SIGNING_PRIVATE_KEY` 등록 완료, 비밀 키 파일 `keys/`는 저장소에 커밋되지 않음. `@tauri-apps/cli`는 서명기로만 사용)
  - **공개 릴리스 현황**: <https://github.com/zagk/momsory> 공개 저장소, **v0.1.7**(2026-12-30, 태그 `v0.1.7` = 커밋 `b3a1e46`, Release 워크플로 실행 `52686212599` 성공 23m45s)이 첫 GPUI 릴리스입니다. 자산: `latest.json`(1,679B)·`momsory_0.1.7_x64-setup.exe`(20,578,713B ≈ 19.63MiB, ProductVersion 0.1.7)·`momsory_0.1.7_x64-setup.exe.sig`(436B)·`momsory_0.1.7_portable_x64.zip`(28,600,299B ≈ 27.27MiB, `momsory-gpui.exe` 72,524,800B + 빈 `settings.json` + `README.txt`). `latest.json`의 `signature`가 게시된 `.exe.sig`와 일치하고, 내장 업데이터 공개 키로 0.1.7 서명·버전 바인딩 검증을 통과(0.1.8 거부)했습니다. 다운로드한 설치본의 무음 설치→앱 실행(`momsory` 창)→언인스톨 정리와 포터블 zip 실행(포터블 모드로 `settings.json`·`library-index.sqlite3`·`themes/` 생성)을 확인했습니다. v0.1.6 이하와 Tauri 소스는 레거시로 남아 있으며, 새 버전 배포는 버전을 올리고 `v<버전>` 태그를 푸시하면 됩니다. 상세 기록은 `crates/momsory-gpui/README.md`.
  - 수동 배포(로컬): `powershell -File scripts\build-release.ps1 -Password "<키 암호>"` → `powershell -File scripts\make-latest-json.ps1 -Version 0.1.7 -Repo <owner>/<repo> -ArtifactPath target\release\momsory_0.1.7_x64-setup.exe -NotesFile notes.md` → `gh release create v0.1.7 target\release\momsory_0.1.7_x64-setup.exe target\release\momsory_0.1.7_x64-setup.exe.sig target\release\latest.json target\release\momsory_0.1.7_portable_x64.zip --title "momsory 0.1.7" --notes-file notes.md`
  - `make-latest-json.ps1`는 `-BaseUrl <HTTPS 정적 호스트 기준 URL>`도 지원합니다(`<BaseUrl>/<tag>/<파일명>`).

Tauri 앱(레거시) 디버그 빌드 — 프론트엔드를 내장한 독립 실행(개발 서버 없이 실행). GPUI 개발 실행은 위의 `cargo build -p momsory-gpui` → `target\debug\momsory-gpui.exe`를 사용합니다.

```powershell
npm.cmd run build
cargo build -p momsory --features custom-protocol
target\debug\momsory.exe
```

> `cargo build -p momsory`만 실행하면 Tauri 개발 모드로 빌드되어 `http://localhost:1420`(Vite 개발 서버)을 바라봅니다. Vite 없이 실행하려면 `custom-protocol` 기능을 켜세요. (`npm run tauri dev`는 Vite를 함께 띄우므로 그대로 동작)

```powershell
npm run check                                   # svelte-check
npm run build                                   # Vite 프로덕션 빌드
cargo test -p audio-core -p app-core -p skin-core -p plugin-host -- --test-threads=1
cargo test -p momsory --lib
target\debug\skin.exe validate skins\modern
```

> 현재 자동 테스트 **110개 통과**: `app-core` 66(단위 16 + 통합 50), `audio-core` 12, `skin-core` 23, `plugin-host` 6, `momsory` 라이브러리 3(SMTC). `npm run check` 0 errors / 0 warnings.
- `audio-core` 테스트는 실제 출력 장치가 필요하며, 볼륨 0으로 생성한 WAV를 재생해
  디코딩→리샘플→EQ→스펙트럼→출력→종료→일시정지→시크를 검증합니다.
- `audio-core`의 ReplayGain 단위 테스트(감쇠 변환·피크 리미팅·부스트 무시), 갭리스 E2E(예약한 다음 WAV가 같은 ring에서 이어지고 `TrackAdvanced` 경계가 맞으며 첫 스트림에 `TrackEnded`가 오지 않음, 경계 후 위치 리셋), 플러그인 체인 E2E를 포함합니다.
- `app-core` 테스트는 임시 폴더에 WAV/이미지를 만들어 다중 폴더 추가, 커버 인식(하위 폴더 상속 포함),
  중복 제거, 자동 다음 곡, 순서 변경, 곡/폴더 제거 후 재시작 복원, M3U 저장, 상대경로 M3U 불러오기, M3U 저장·열기 경로 기억·재시작 복원·사라진 파일 정리(`m3u_history_remembers_saved_and_opened_files_and_prunes_missing`), M3U 가져오기의 재생목록 전용 추가·재스캔/재시작 유지(`m3u_import_adds_playlist_only_tracks_that_survive_rescan_and_restart`), 큰 커버 축소·작은/손상 이미지 원본 유지(`cover_thumbnails_downscale_large_raster_and_preserve_small_or_invalid_images`),
  모드/EQ/뷰 설정 저장, ReplayGain 모드 선택·저장·재시작 복원, 갭리스 자동 진행(경계 전환 후 최종 종료), 스킨 로딩(내장/사용자/폴백), 스킨 메이커 저장(검증·에셋 기록·예약 id 거부·덮어쓰기)을 검증합니다.
- `skin-core` 테스트는 내장 스킨 검증, 포맷 왕복/멱등성, 오류 진단 코드·경로·힌트, Animator/disabledResource 검증, **Image 9-slice 인셋 검증·프리뷰 렌더**(너무 큰 인셋/음수/리소스 없음 오류), 에셋 누락 검사, 카탈로그를 검증합니다. 컨테이너/앵커 관련으로는 **중첩 Container·anchor 검증**(자식 경계 초과 경로, 트리 전체 id 중복, 중복 앵커 엣지, 음수 radius, 잘못된 엣지/누락 children 파싱 오류, 기본 앵커 생략·포맷 왕복/멱등성), **중첩 깊이 제한**(`CONTAINER_TOO_DEEP`), **앵커 레이아웃 재계산**(늘이기·우하단 고정·가운데·기본 고정·최소 1px, `resize_skin` 시 중첩 컨테이너 자식까지 재귀, 재계산 후 검증 통과), **중첩 컨테이너 프리뷰 렌더**(기본 400×240 및 `resize_skin` 후 520×300 PNG 치수·변화 확인), **프리뷰 상태/프레임 픽스처**(`preview_state_and_animator_frame_fixtures`: playing/paused/stopped와 frame 0/2/5%4에 따른 Animator 프레임 색 픽셀, playing일 때 alternate 아이콘 픽셀, 상태별 PNG 차이, `PreviewState::parse`), **텍스트 fontSize·리터럴 색 검증/렌더**(`text_font_size_and_literal_color_validate_and_render`: 32px 초록 텍스트 픽셀 검출, fontSize 제거 시 픽셀 수 감소, 500px는 `INVALID_FONT_SIZE`)를 포함합니다.
- `app-core`의 액션 플러그인 테스트는 `album-cover-finder` 내장 메타데이터(kind `action`, action `cover-finder`, menuLabel `커버 찾기`), `actionPluginsEnabled` 저장·재시작 복원, DSP 체인과 독립적인 활성화, 플러그인 비활성 시 `cover_query_for_track`/`apply_downloaded_cover` 거부, 다운로드 커버의 `cover.jpg` 저장·같은 폴더 곡 전체 `cover_path` 갱신·상태 dirty 표시를 검증합니다. `cover_finder` 단위 테스트는 앨범/곡 검색 폴백, 유사도 기반 결과 선택, 100→600 아트워크 URL 승격, 이미지 매직 검증, 로컬 HTTP 서버를 통한 검색·다운로드·저장을 검증합니다.
- `plugin-host` 테스트는 매니페스트 파싱·파라미터 범위·ABI 검증, 잘못된 WASM 차단, 청크 처리, 파라미터 반영(dry/wet·drive·mix 클램프), 오류 반환/연료 소진, `action` 매니페스트(`action`/`menuLabel` 필요·파라미터 금지) 검증을 다룹니다.
- `skin-core`의 `knob_widget_validates_and_renders`는 `Knob` 위젯(볼륨 `player.volume`/`player.setVolume`, 시크 `player.positionMs`/`player.durationMs`/`player.seek`)이 검증·정규 포맷 왕복되고 오프라인 프리뷰 PNG로 렌더되는지, 버튼 액션을 넣으면 `ACTION_KIND_MISMATCH`, 볼륨에 잘못된 바인딩을 넣으면 `SLIDER_BINDING_MISMATCH`로 거부되는지 검증합니다.
- `skin-core`의 `legacy_window_shape_is_ignored_and_dropped`은 창 모양 기능 제거 후에도 예전 스킨의 `shape` 필드가 하위 호환으로 로드·프리뷰되고 정규 포맷에서 제거되는지 검증합니다.
- `skin-core`의 `image_slider_and_knob_resources_validate_and_render`는 `Slider`의 `trackResource`/`fillResource`/`thumbResource`와 `Knob`의 `trackResource`/`capResource`가 검증·포맷 왕복되고 프리뷰 PNG로 렌더되는지, `Slider`의 `capResource`·`Knob`의 `thumbResource`는 `UNSUPPORTED_STYLE_RESOURCE`, 없는 리소스는 `UNKNOWN_RESOURCE`로 거부되는지 검증합니다. `vu_meter_validates_roundtrips_and_renders`는 `VuMeter`의 가로 스테레오/세로 모노 구성·스타일 토큰·정규 포맷 왕복·프리뷰 렌더와 `INVALID_METER_SEGMENTS`/`INVALID_METER_GAP`/`UNKNOWN_COLOR_TOKEN` 진단을 검증합니다. `audio-core`의 `meter_levels_are_stereo_and_ignore_right_when_left_only`는 좌채널 전용 신호에서 L만 상승하고 R은 0에 가까우며 무음에서 감쇠하는지, `spectrum_and_equalizer_run_while_playing`은 실제 재생 중 `levels_snapshot()`의 좌우 레벨이 상승하고 `set_spectrum_active(false)` 시 0으로 초기화되는지 검증합니다.
- `skin-core`의 `responsive_defaults_true_and_false_roundtrips_with_chrome_theme`은 `responsive` 미지정 스킨이 기본 `true`로 파싱되고 정규 포맷에서 `true`·`chrome` 생략, `"responsive": false` 명시 시 포맷에 유지·왕복/멱등성, `"responsive": true` 명시도 기본값과 동일하게 생략, `"chrome": "odyssey"`/`"default"` 프리셋은 포맷·재파싱 보존, 알 수 없는 `"chrome"`은 `UNKNOWN_CHROME_THEME`(`$.chrome`) 진단, 루트 가로 확장 시 앵커 요소가 늘어나는지 검증합니다. 내장 스킨 테스트는 숨김 Modern 템플릿(`responsive` 기본 true·`chrome: "default"`·768×281·1024 확장 및 430 세로 확장 시 커버·제목 세로 가운데 정렬, 시크·트랜스포트 하단 고정)·Odyssey(최상위 41요소·`responsive: true`·`chrome: "odyssey"`·SVG 에셋 16개·767 확장 시 `mod-program` 455·`mod-output` x=613·`mod-faders` x=703·`brand` x=635·`stage-controls` x=667·높이 236 유지)를 검증합니다.
- `skin-core`의 `chrome_palette_roundtrips_and_validates_colors`는 9색 `chromePalette`(camelCase `panelAlt`/`onControl`/`accentAlt` 포함)가 검증·저장되고 정규 포맷에 그대로 직렬화·재파싱되는지, 잘못된 색은 `INVALID_CHROME_PALETTE_COLOR`(`$.chromePalette.panel`), 필드 누락은 파싱 오류로 거부되는지 검증합니다.
- `skin-core`의 `custom_fixture_controls_bound_text_and_numbers`·`fixture_time_formatting`은 기본 픽스처("Midnight Drive"/`1:07`/`3:45`), 커스텀 픽스처의 텍스트 바인딩(XML 이스케이프 포함)·`paused` 상태·`2:05`/`4:00` 시간·시크 슬라이더 채움(125/240 → `width="156.25"`)·볼륨/대기열 수, stopped에서 트랙 바인딩 숨김·`0:00`, `PreviewFixture::format_time`(`0:00`/`1:07`/`2:05`/`60:00`)을 검증합니다.
- `app-core`의 `background_initial_scan_fills_queue_after_worker_scan`·`background_scan_applies_library_changes_made_while_scanning`·`background_scan_of_empty_library_clears_scanning`은 `new_deferred`의 초기 `scanning=true`·빈 대기열·`scanProgress={0,0}`, 락 밖 `run_background_scan` 결과를 `finish_background_scan`으로 반영했을 때 `tick()` 스냅샷의 `scanning=false`·`scanProgress=None`·대기열 채움·`stateSeq` 증가, 진행 틱 `[(0,2),(1,2),(2,2)]`와 `set_scan_progress` 스냅샷, 스캔 중 새 폴더 추가 시 오래된 워커 결과가 새 폴더를 지우지 않고 `rescan_sources`로 재조정, 빈 라이브러리에서도 `state_dirty`로 `scanning=false` 스냅샷을 내보내는지 검증합니다.
- `app-core`의 `background_scan_reports_progress_and_honors_cancel`은 12곡(3폴더×4) 소스에서 진행 틱 `(0,12)…(5,12)` 중 5번째에서 취소 플래그를 세워 `BackgroundScan { cancelled:true, scanned:5, total:12, tracks:5 }`와 `skip retain`(부분 큐만 반영)을 확인하고, `finish_background_scan` 후 `scanning=false`·`scanProgress=None`·대기열 5곡, 이어서 다시 전체 스캔하면 `added=7`로 총 12곡이 채워지는지 검증합니다.
- `app-core`의 `custom_templates_save_overwrite_delete_and_persist`는 Container 템플릿 저장(이름 trim, 기본 anchor 생략 정규화, state·tick 스냅샷 반영), 이름 대소문자 무시 덮어쓰기, 빈 이름·40자 초과·제어 문자·비 Container·알 수 없는 type·크기 4px/5000px 거부, 재시작 복원, 최대 20개 제한(제한에서도 기존 이름 덮어쓰기 허용), 대소문자 무시 삭제·없는 이름 무동작, 설정 파일 `customTemplates` 저장을 검증합니다.
- `momsory` 라이브러리 테스트 `smtc::imp::tests::{button_state_follows_queue_and_playback, thumbnail_key_tracks_cover_identity, winrt_paths_strip_verbatim_prefix}`는 큐 길이·반복 모드·재생 상태별 SMTC 버튼 활성 상태(빈 큐 전부 비활성, 한 곡·반복 off에서 다음/이전 비활성, 반복 시 활성, 재생/일시정지/정지)와 썸네일 식별자(커버 없음/사라진 커버 → 대체 아이콘, 같은 커버를 쓰는 다른 곡은 동일 키=캐시 히트, 커버 파일 내용 변경 시 키 변경), 그리고 WinRT에 넘기는 커버 경로의 `\\?\`·`\\?\UNC\` 접두사 제거를 검증합니다.
- `app-core`의 `library_and_playlist_views_persist`는 기본 보기(list/list), `set_library_view(Grid)`·`set_playlist_view(Thumbnail)` 후 `tick()` 스냅샷과 설정 파일(`"libraryView":"grid"`, `"playlistView":"thumbnail"`), 재시작 복원, `libraryView=thumbnailTracks`·`playlistView=masonry`/`gallery` 조합 저장, 예전 `libraryView=thumbnail` 설정의 `thumbnailTracks` 로드·정규화, 새 키가 없는 이전 설정 파일의 list 폴백을 검증합니다. `legacy_library_thumbnail_view_loads_as_thumbnail_tracks`는 `"libraryView":"thumbnail"`만 있는 설정이 `thumbnailTracks`로 로드되고 다음 저장에서 `"thumbnailTracks"`로 정규화되는지 검증합니다.
- `app-core`의 `library_width_clamps_and_persists`는 기본 너비 310, `set_library_width(432)` 후 스냅샷·설정 파일(`"libraryWidth":432.0`), 220/560 클램프, `NaN` 거부(이전 값 유지), 재시작 복원, 설정 파일의 범위 밖 값(9999→560) 로드 시 클램프, 필드 없는 이전 설정의 기본값 310을 검증합니다.
- `app-core` 레이아웃 단위 테스트(`layout::tests`, 3개): `default_layout_round_trips_json_and_keeps_legacy_flags`는 기본 트리(`version:1`,`preset:"default"`, row `[432.0,"fill"]`, library leaf hidden, column `["auto","fill"]`)의 JSON 왕복과 `libraryWidth`/hidden 헬퍼를, `normalized_rejects_bad_trees_and_clamps_sizes`는 라이브러리 9999→560 클램프와 중복 패널·버전 99·fill 2개·크기 개수 불일치 거부, 6개 내장 프리셋 id(`player-bottom`·`player-bottom-library-right` 포함) 보존을, `hidden_and_size_updates_edit_leaves_without_breaking_fill`은 leaf hidden/크기 편집이 fill 슬롯을 덮어쓰지 않는지 검증합니다.
- `app-core`의 `layout_migrates_from_legacy_fields_and_persists`는 `libraryWidth:432`/`libraryHidden:true`/`playlistHidden:true`만 있는 설정을 열면 버전 1 기본 트리로 마이그레이션되어 즉시 `settings.json`에 `layout`(root·hidden·legacy 동기화)이 저장되는지, 이후 레거시 필드를 충돌 값으로 바꿔도 저장된 트리가 우선하는지, 레거시 setter(`set_library_hidden`/`set_playlist_hidden`/`set_library_width(480)`)가 트리 leaf hidden과 라이브러리 px를 갱신·저장하는지 검증합니다.
- `app-core`의 `set_layout_validates_presets_and_persists`는 `player-top` 트리 적용 시 클램프(라이브러리 9999→560)·`tick` 스냅샷·설정 저장·동일 레이아웃 재적용 no-op, 버전/중복 패널/fill 2개/크기 개수/누락 패널 거부(이전 유지), 알 수 없는 preset→`custom`, `library-right`(라이브러리 100→220, 플레이어 auto, hidden leaf 2개) 저장·재시작 복원을 검증합니다.
- `app-core`의 `move_folder_reorders_groups_keeps_current_and_persists`는 3폴더×2곡 큐에서 `A,B,C` 순서를 확인한 뒤 `move_folder(C, A, after)`→`A,C,B`(현재 재생 곡이 A2에서 인덱스 1로 따라오고 재생 유지), `move_folder(C, A, before)`→`C,A,B`, `move_folder(A, B, after)`→`C,B,A`, 자기 자신/이미 올바른 위치로의 no-op, 없는 폴더 거부, `trackOrder` 설정 저장과 재시작 복원, 각 폴더 안 곡 순서 보존을 검증합니다.
- `app-core`의 `panel_visibility_toggles_persist_and_default_visible`은 `libraryHidden`/`playlistHidden` 기본 false, `set_library_hidden(true)` 시 dirty 스냅샷·같은 값 반복은 dirty 아님, `set_playlist_hidden(true)` 설정 파일 저장, 재시작 복원, 다시 표시, 필드 없는 이전 설정의 기본 표시를 검증합니다.
- `app-core`의 `library_folder_order_is_independent_from_playlist_order`는 3폴더×2곡에서 초기 `libraryFolderOrder`가 큐 폴더 순서로 저장되는지, 재생목록 `move_folder(C→A 앞)` 후 큐는 `C,A,B`로 바뀌어도 `libraryFolderOrder`는 `A,B,C` 그대로인지, 라이브러리 `set_library_folder_order(C,B,A)` 후 라이브러리 순서만 바뀌고 큐 순서는 `C,A,B` 그대로인지, 중복/빈/없는 키가 정리되고 누락 폴더가 뒤에 추가되는지(`[B, missing, B]` → `B,C,A`), 재시작 후 큐 순서와 라이브러리 순서가 각각 독립적으로 복원되는지 검증합니다.
- `app-core`의 `background_add_scan_reports_progress_and_appends_tracks`는 `begin_add_scan`이 `scanning=true`·`scanProgress={0,0}`으로 시작하고 스캔 중 중복 시작을 거부하는지, `run_add_paths_scan`이 락 밖에서 `(0,3)…(3,3)` 진행률을 보고하고 3트랙을 반환하는지, 스캔 중 기존 큐가 유지되는지, `finish_add_paths_scan` 후 큐 3트랙·소스 등록·`scanning=false`·설정 `sources`/`trackOrder` 저장·같은 폴더 재추가 시 중복 0인지, 없는 경로는 즉시 오류로 `scanning=false` 유지인지 검증합니다. `background_add_scan_cancel_keeps_partial_tracks_and_clears_state`는 6파일 스캔 중 첫 파일 읽고 취소 시 `cancelled=true`·`scanned=1`·부분 1트랙만 반환·`finish` 후 큐 1트랙·소스 등록·`scanning=false`·`scanProgress=None`을 검증합니다.
- `app-core`의 `remove_all_sources_clears_library_and_readding_restores`는 2개 소스·3트랙(재생 중)에서 `remove_all_sources()`가 큐·소스·현재 곡·재생 상태·`libraryFolderOrder`를 비우고(3곡 제거), 파일은 유지되며 `excludedTracks` 3개·설정 `sources`/`trackOrder` 빈 배열 저장, 빈 상태에서 재호출 시 0 반환(멱등), 첫 폴더를 다시 추가하면 해당 폴더의 제외 항목만 지워져 2트랙 복원·`excludedTracks` 1개(다른 폴더는 제외 유지)를 검증합니다.
- `app-core`의 `save_user_skin_roundtrip_and_validation`은 `chrome: "odyssey"` 프리셋과 기본 `responsive=true`가 저장·재로드되고 알 수 없는 크롬 프리셋(`"neon"`)이 거부되는지도 확인합니다.
- `app-core`의 `skins_dir_override_and_delete_user_skin_to_recycle_bin`은 `new_deferred_with_storage_and_skins`로 사용자 스킨 폴더를 실행 파일 옆 `skins`로 지정하면 스킨 JSON·에셋이 그곳에 저장되고, `delete_user_skin`이 내장/예약 id를 거부하며 사용자 스킨 폴더를 Windows 휴지통으로 이동하고 목록에서 제거하는지, 활성 사용자 스킨이었으면 기본 Modern으로 폴백해 설정에 저장하는지 검증합니다.
- `app-core`의 `appearance_settings_are_sanitized_and_persist`는 두 팬의 기본값(`13px / #e3eaf2 / 12.5px / #c6d2e0 / 100%`), 라이브러리 범위 클램프(제목 99→24, 트랙 1→9, 썸네일 999→160)·색 정규화(`#AbCdEf`→`#abcdef`)·잘못된 색 기본값 폴백, 다른 팬 미변경, 재생목록 유효 값 저장(`"appearance"`의 `titleSize/titleColor/...`), 재시작 복원, `NaN` 크기 기본값 폴백·잘못된 색 기본값·범위 밖 클램프, 설정 파일의 잘못된 저장값 로드 시 정규화, 이전 설정 파일의 기본값을 검증합니다.
- `app-core`의 `close_to_tray_defaults_on_and_persists`는 기본 `true`, `set_close_to_tray(false)` 후 스냅샷·`closeToTray:false` 저장·재시작 복원, 다시 켜기, 필드 없는 이전 설정 파일의 기본 `true`를 검증합니다.
- `app-core`의 `track_colors_set_clear_and_persist`는 기본 색 없음, `set_track_color(id, Some("#AbCdEf"))` 후 스냅샷·`"trackColors"`에 `#abcdef` 정규화 저장, 두 번째 곡 색, 잘못된 색(`red`)·없는 `track_id` 거부(이전 값 유지), `None`·빈 문자열로 해제, 재시작 복원, 저장 파일의 잘못된 색 항목 제거·유효 색 정규화, `trackColors` 없는 이전 설정 파일의 빈 맵 기본값을 검증합니다.
- `app-core`의 `confirm_delete_defaults_on_and_persists`는 삭제 시 확인 기본 `true`, `set_confirm_delete(false)` 후 스냅샷·`"confirmDelete":false` 저장·재시작 복원, 이전 설정 파일 기본 `true`를 검증합니다.
- `app-core`의 `portable_storage_moves_settings_and_index_and_restores`는 기본 앱 데이터 저장소 경로, `set_portable_storage(true)` 시 `settings.json`·`library-index.sqlite3`를 실행 파일 폴더로 복사·최신 설정 반영·`portable=true`/`storageDir` 전환, 휴대용 중 변경한 설정이 실행 파일 폴더에만 기록되고 앱 데이터 사본은 그대로인지, `new_with_storage` 재시작 복원, `set_portable_storage(false)` 시 최신 설정·인덱스를 앱 데이터로 되돌리고 실행 파일 폴더 사본 제거·일반 시작 복원, 디렉터리를 만들 수 없는 대상에서 오류 후 이전 상태 유지를 검증합니다.
- `app-core`의 `delete_track_and_folder_move_files_to_recycle_bin`은 재생 중 곡 삭제 시 정지 후 파일이 휴지통으로 이동(`SHFileOperationW`+`FOF_ALLOWUNDO`, 원본 경로 사라짐)·대기열 제거·`excludedTracks`에 남기지 않음·`trackColors` 정리, 폴더 삭제 시 소속 곡 파일 전체 이동·카운트 반환, 단일 파일 소스 삭제 시 소스 항목도 제거, 남은 곡만 재시작 복원을 검증합니다.
- `app-core`의 `delete_to_trash_defaults_off_and_list_only_delete_keeps_files`는 `confirmDelete` 기본 켜짐·`deleteToTrash` 기본 꺼짐, `set_delete_to_trash(true)` 후 스냅샷·`"deleteToTrash":true` 저장·재시작 복원·끄기, 이전 설정 파일 기본 꺼짐을 검증하고, `delete_track_with_mode(false)`/`delete_folder_with_mode(false)`가 파일을 유지한 채 목록에서만 제거하고 `excludedTracks`에 기록해 폴더 재추가 시 복원되는지 확인합니다.
- `app-core`의 `odyssey_builtin_skin_loads_with_all_assets`·`skin-core`의 `odyssey_builtin_skin_is_valid_and_renders`는 내장 목록에 `odyssey`/`Odyssey Synth`가 포함되는지, 활성화 시 최상위 41개 요소·16개 SVG 에셋 data URL 번들·기본 반응형 560×236(`responsive=true`)·`chrome="odyssey"`가 로드되는지, 재시작 후 활성 스킨이 유지되는지, 오프라인 프리뷰가 PNG로 렌더되는지, `builtin_skins()`/`builtin_assets()`/`builtin_templates()`가 목록용 `odyssey`(16개)와 숨김 Modern 템플릿 `modern`(20개)을 구분해 반환하고 `classic-demo`가 제거되었는지 검증합니다. `save_user_skin_roundtrip_and_validation`은 스킨 메이커 저장 시 `chrome: "odyssey"` 프리셋과 기본 `responsive=true`가 저장·재로드되고 알 수 없는 크롬 프리셋이 거부되는지도 확인합니다.
- `app-core`의 `remove_source_drops_folder_tracks_and_persists`·`remove_source_matches_plain_configured_paths`는 소스 제거 시 하위 폴더 곡까지 제거·재생 중이 아닌 곡 유지, 재생 중인 곡의 소스 제거 시 정지, 알 수 없는 경로 무동작, 설정 `sources` 저장·재시작 시 미복원, 폴더 재추가 시 곡 복원, 설정에 일반(비 verbatim) 경로가 저장돼 있어도 canonical `\\?\` 트랙 경로가 제거되는지 검증합니다.
- **반응형 스킨 수동 E2E**(디버그 standalone + WebView2 CDP + 스크린샷, 세로 확장 시절 기록): `responsive: true` 중첩 컨테이너 스킨(560×236, main/transport 앵커)으로 기본 창(1120)에서 `wrap=768` → 뷰포트 `768×236`, `main=736px`, `transport=688px`, `prev.left=24` / `play.left=320`(가운데) / `next.left=628`(우측 고정) 확인 → 창을 1440으로 키우면 `wrap=1072` → 뷰포트 `1072×236`, `main=1040`, `transport=992`, `play.left=472`, `next.left=932` → 900으로 줄이면(컴팩트 사이드바) `wrap=604` → 뷰포트 `604×236`, `main=572`, `transport=524`, `play.left=238`, `next.left=464` → 내장 `classic-demo`(비반응형)는 `wrap=1072`에서도 뷰포트 `560×236` 유지 → 스킨 메이커의 `responsive` 체크박스가 켜짐으로 표시되고 편집 미리보기는 `560×236` → 체크 해제 후 저장 시 메인 뷰포트가 `560×236`으로 고정되고 저장된 `skin.json`에 `responsive` 키가 없음 확인. 스크린샷(1120/1440)을 직접 열어 확장 레이아웃 확인
- **스킨 통합 수동 E2E**(디버그 standalone 빌드 + WebView2 CDP + 스크린샷 확인): 중첩 컨테이너 사용자 스킨을 활성화해 메인 렌더러의 `.sk-container` 2개·560×236 렌더 확인 → 스킨 메이커에서 레이어 15개(중첩 13, 들여쓰기 6/18/30px) 확인 → `main` 컨테이너 선택 시 앵커 4개 활성·clip·자식 수 표시 → `play`(transport 자식) 선택 시 부모 배지·로컬 좌표 표시, 오른쪽 앵커 On/Off에 따라 요약 문구 변경 → 스킨 크기를 760×300으로 키우면 `title` 폭 620·`accent-line` 폭 696(높이 2 유지)·`transport` 680×56·우측 고정 `volume`/`signal-bars`/`next` 이동·`play` 가운데 유지 확인 → `transport` W를 600으로 줄이면 `next` 우측 고정 이동·`play` 중앙 이동·`file` 폭 축소, **Undo로 원복** 확인 → 선택한 컨테이너 안에 새 Text(`text-16`, 로컬 102,8,180×24) 추가 → 저장 후 편집기 닫힘, **메인 렌더러가 760×300 새 번들로 즉시 갱신**, 저장된 `skin.json`의 재배치된 rect·anchor·중첩 `text-16` 확인. 별도로 `skin preview --size 760x300` PNG를 직접 열어 클리핑·둥근 모서리·앵커 재배치를 시각 확인했습니다.
- `plugin-host` 테스트는 매니페스트/파라미터/종류 검증, 예제 WASM의 청크 처리, 파라미터 반영(dry 패스스루·drive 차이·잘못된 인덱스·set_param 누락), 불량 모듈/ABI 거부, 무한 루프의 연료 트랩을 검증합니다.
- `audio-core`의 플러그인 E2E는 실제 재생 경로(디코드→리샘플→WASM DSP→EQ→스펙트럼)에서 오류 없이 완주하는지 확인합니다.
- `app-core`의 플러그인 테스트는 DSP 파라미터 클램프·라이브 반영·저장, 내장/사용자 시각화 목록·단일 활성·스크립트 조회·비활성화, DSP 체인 독립성을 검증합니다.
- `app-core`의 `host_accessors_reflect_playback_status_and_position`은 SMTC/트레이가 쓰는 `playback_status()`·`current_position_ms()`가 정지/재생/일시정지/정지 상태에서 올바른지 검증합니다.
- `app-core`의 `rescan_sources_reconciles_files_and_playback`은 변화 없음(no-op), 재생 중 파일 추가·삭제·커버 추가 시 순서 유지·재생 지속·커버 갱신·`trackOrder` 저장, 재생 중인 파일 삭제 시 정지를 검증합니다.
- `app-core`의 `watch_folders_setting_defaults_on_and_persists`는 이전 설정 파일에 `watchFolders`가 없을 때 기본 켜짐, 끄기 저장, 재시작 후 복원을 검증합니다.
- `app-core`의 `sqlite_index_caches_metadata_and_invalidates_on_change`는 첫 스캔 후 `<config>/library-index.sqlite3` 생성과 파일당 1행 저장, 캐시 행을 변조(같은 mtime/size)한 뒤 재시작 시 **태그를 다시 읽지 않고 캐시 값을 사용**하는지, 파일을 다시 쓰면(크기·mtime 변경) 캐시가 무효화되어 태그 재읽기·행 갱신이 일어나는지, 전체 재스캔이 삭제된 파일의 행을 정리하는지 검증합니다.
- `app-core`의 `apply_fs_changes_handles_add_modify_delete_covers`는 관련 없는 파일·소스 밖 이벤트 무시, 새 오디오 추가(뒤에 추가·재생 유지), 루트 커버 추가(하위 상속 포함 전체 갱신), 하위 폴더 커버 추가(그 하위 트리만 가까운 커버로 교체), 하위 커버 삭제(상위 커버로 폴백), 오디오 수정(제자리 갱신·길이 재읽기), 비재생 곡 삭제(재생 유지·인덱스 이동), 이름 변경(제거+추가), 단일 파일 소스의 부모 폴더 커버 변경, 재생 중인 파일 삭제(정지), `trackOrder` 저장을 검증합니다.
- `app-core`의 `folder_add_and_rename_keep_current_index`는 새 하위 폴더+파일 이벤트의 재귀 스캔과 폴더 이름 변경(구 디렉터리/자식 제거 + 새 디렉터리/자식 추가) 중 현재 재생 곡의 인덱스가 유지되는지 검증합니다.
- `app-core` 단위 테스트 `search::tests::{parse_handles_fields_quotes_negation_and_unknown_prefixes, matching_respects_fields_phrases_negation_and_extensions}`는 검색식 토큰화(필드·문구·부정·미지 접두사·닫히지 않은 따옴표·빈 값 무시·`filename` 별칭)와 매칭(필드별 하이테이스트, `ext` 정확 일치, 대소문자 무시, 제외, 일반 검색 범위)을 검증합니다.
- `app-core`의 `search_queue_and_sort_queue_work_together`는 실제 WAV 대기열에서 고급 검색 인덱스(필드·제외·확장자·빈 결과), 제목/시간/파일명 정렬 오름·내림차순(동점 안정성·아티스트 없는 곡 뒤로), 정렬 중 재생/일시정지 유지와 `current_index` 추적, 정렬 후 검색 인덱스 갱신, `trackOrder` 저장을 검증합니다.
- `app-core`의 `smart_playlists_save_overwrite_delete_and_persist`는 빈 이름/빈 검색식/40자 초과 이름 거부, 이름 대소문자 무시 덮어쓰기, 설정 저장·재시작 복원, 대소문자 무시 삭제·없는 이름 무동작, 최대 20개 제한(제한 상태에서 기존 항목 덮어쓰기는 허용), 저장한 검색식의 `search_queue` 사용을 검증합니다. `host_accessors_reflect_playback_status_and_position`은 `state()` 호출마다 `stateSeq`가 증가하는지도 확인합니다.
- **플랫폼 통합 수동 E2E**(디버그 standalone 빌드 + WebView2 CDP + WinRT SMTC + 레지스트리 확인):
  - 1차: 창 상태 복원(`900x600@100,80` → 이동/리사이즈 `1000x700@200,150` → `Ctrl+Q` 종료 시 `984x661@200,150` 저장 → 재실행 시 동일 복원), 단일 인스턴스, SMTC 세션 생성과 `Space` 재생 → SMTC 일시정지/재개/다음/이전/시크/정지·제목·커버 썸네일 갱신
  - 2차: 자동 시작 UI 토글 → `HKCU\...\Run`에 `[momsory] = "<exe>" --hidden` 등록, 해제 시 제거. `--hidden` 실행 시 `Tauri Window visible=False` → 두 번째 실행이 즉시 종료되며 첫 인스턴스 창 `visible=True`로 복원. 폴더 감시로 재생 중 `Gamma` 추가(+1, 재생 유지) → `cover.png` 추가(~3) → `Beta` 삭제(-1, 재생 유지) → 재생 중 `Alpha` 삭제(-1, 정지·SMTC `Stopped`) → 감시 끄고 `Delta` 추가(무시) → 감시 켜면 누락분 자동 반영(+1) 및 `settings.json`의 `trackOrder`·`watchFolders` 저장 확인
  - 3차(스킨): 중첩 Container·앵커 편집 E2E는 위 스킨 통합 E2E 항목 참고
  - 4차(SQLite 인덱스 + 증분 감시): 앱 시작 전체 스캔으로 `<config>/library-index.sqlite3`(12KB) 생성 확인 → `Space`로 `Alpha`(120초) 재생(`idx=0`) → `Gamma`(120초) 추가(`+1`, `idx=0` 재생 유지) → `cover.png` 추가(`~3`, 3곡 커버) → `Beta` 삭제(`-1`, 재생 유지) → `Gamma`를 3초로 다시 쓰기(`~1`, 길이 120000→3000ms) → `Sub/Sub Song.wav`(새 폴더) 추가(`+1`, `Sub/Sub Song.wav`) → `Sub`→`Renamed` 폴더 이름 변경(`+1 -1`, `Renamed/Sub Song.wav`, `idx=0` 유지) → 재생 중 `Alpha` 삭제(`-1`, 목록 `[Gamma, Renamed/Sub Song.wav]`, `stopped`, `idx=null`). stderr 로그 `+1 / ~3 / -1 / ~1 / +1 / +1 -1 / -1`, 인덱스 DB 잔존 확인 후 정리
  - 5차(반응형 스킨): `responsive` 스킨·중첩 컨테이너 E2E는 위 스킨 항목들 참고
  - 6차(고급 검색·정렬): 4곡(`album/beta.wav` 20초, `alpha.wav` 10초, `rock/delta.wav` 15초, `zeta.wav` 30초) 초기 순서 `[beta, alpha, delta, zeta]` → 제목 오름차순 `[alpha, beta, delta, zeta]` → ↓ 토글 `[zeta, delta, beta, alpha]` → 시간(내림) `[zeta, beta, delta, alpha]` → ↑ `[alpha, delta, beta, zeta]` → `delta` 행 클릭 재생(`idx=1, playing`) → 파일명 오름차순 정렬 시 `[alpha, beta, delta, zeta]`, `idx=2`로 이동해도 `current=delta, playing` 유지·토스트 표시 → 검색 `ext:wav -folder:album` → `[alpha, delta, zeta]`(`3/4`), `folder:album` → `[beta]`(`1/4`), `title:alpha album:album` → 결과 없음+문법 힌트, `"eta" -file:zeta` → `[beta]`, `artist:pink` → 없음, `delta` → `[delta]` → 갤러리 보기에서 `folder:album` 필터 시 카드 1개 → 필터 지우면 4곡 복원 → 종료 후 `settings.json` `trackOrder`가 `[alpha.wav, beta.wav, delta.wav, zeta.wav]`로 저장됨. 스크린샷으로 정렬·검색 UI 배치 확인
  - 7차(가상 스크롤 + 스마트 재생목록): 260곡(160 jazz/100 rock, 0.4초 WAV) 대기열 → 목록 DOM은 25행만 렌더(`count=260`, 하단 스페이서 10810px, `scrollHeight=11992`) → 맨 아래로 스크롤 시 16행·마지막 `rock-100` → 행 130 부근으로 스크롤 시 첫 렌더 `jazz-123`(예상 `jazz-123`, 표시 번호 123)·스페이서 5612/5198px → 첫 행 핸들을 둘째 행 아래 절반으로 합성 드래그 시 `[jazz-002, jazz-001, jazz-003]`로 교체(가상 목록에서 좌표 기반 드래그 동작) → 파일명 정렬 오름 `jazz-001…`·내림 `rock-100, rock-099, …, rock-076`(하단 `jazz-001`) → `folder:rock` 필터 시 DOM 25행·`100/260`·첫 행 `rock-001` → 북마크 팝오버: 빈 이름은 저장 버튼 비활성 → "Rock Only" 입력 후 저장 시 팝오버 닫힘·토스트·`smartPlaylists=[{Rock Only, folder:rock}]` → 재열기 시 활성 항목 강조·이름 자동 채움, Esc 닫기 → 필터 비우고(260곡) 팝오버에서 항목 클릭 → `folder:rock` 적용(`100/260`) → 삭제 클릭 시 목록 비움·상태 0개 → `ext:wav -folder:jazz`로 "Wav Only" 저장 후 종료, `settings.json`의 `smartPlaylists`·`trackOrder` 확인. 스크린샷으로 가상 목록(스크롤바 포함)·팝오버 UI 확인
  - 8차(스킨 도구 마감): `skin preview --state paused --frame 3`·`--state stopped` PNG를 직접 열어 일시정지(재생 아이콘 전환·`paused` 텍스트·애니메이터 frame 3)·정지(폴백 텍스트·`stopped`·정지 아이콘) 픽스처 확인, JSON `state`/`frame` 출력 확인 → 앱: container-tools 사용자 스킨에서 리소스 3개 썸네일(`IMG`, `src=data:image/svg+xml;base64,…`, 로드 완료) 확인 → `play-btn`(inner 소속 로컬 196,16·절대 226,126)을 인스펙터 셀렉트로 `frame`에 이동(로컬 216,116·절대 유지·레이어 들여쓰기 30→18px) → Undo(inner 복귀)/Redo(frame) → 최상위(226,126) → 다시 inner(196,16) → 컨테이너 `inner`를 frame→최상위(절대 30,110 유지, 자식 play-btn은 `↳ inner`·절대 위치 유지)→frame 복귀(로컬 20,100) → 저장 후 `frame.children=[frame-bg, bars, inner]`, `inner.children=[inner-bg, label, play-btn]`, play-btn rect `196,16,40,40`·anchor `right,top`·alternate `pause`, `skin validate` valid=true 확인. 스크린샷으로 인스펙터 '컨테이너로 이동' UI·레이어 들여쓰기·메인 렌더 확인
  - 9차(백그라운드 스캔 + 자동 업데이트 + 스킨 도구):
    - **백그라운드 초기 스캔**: 3000 WAV(30폴더×100개, 0.25초) 소스 + 인덱스 삭제 후 실행 → 첫 DOM 스냅샷(1.70초)에서 `scanningEl=true`, `.scan-bar` 2개(사이드바·재생목록), 사이드바 `불러오는 중…`·`저장된 음악 폴더의 라이브러리를 불러오는 중…`, 재생목록 `음악 라이브러리를 불러오는 중…`, Now Playing `라이브러리를 불러오는 중…`, `get_state`: `scanning=true, queue=0` 확인·로딩 스크린샷 → 완료(4.75초, 런치 후 5.4초) 시 `scanningEl=false`, `3000곡`, DOM 행 26개(가상 스크롤), `get_state`: `scanning=false, queue=3000`, stderr `[scan] 초기 스캔 완료: 3000곡`, 인덱스 DB 1,290,240바이트 → 인덱스 유지 재실행은 로딩 UI 확인 후 런치 후 1.62초에 3000곡 완료. 스크린샷(로딩/완료) 직접 확인
    - **자동 업데이트**(디버그 빌드 + 로컬 Node HTTP 서버 + `MOMSORY_UPDATER_ENDPOINT=http://127.0.0.1:9261/latest.json`): 최신(0.1.0) 매니페스트 → 모달 `최신 버전을 사용 중입니다`·`현재 버전 v0.1.0`·버튼 `다시 확인`/`닫기` → 0.2.0 매니페스트(한글 노트)로 바꾸고 `다시 확인` → `새 버전 v0.2.0 사용 가능`·`현재 버전 v0.1.0 · 게시 …`·노트 표시 → `지금 설치` → 진행률 10%…90%(`aria-valuenow`, 바 폭 20% 스크린샷) → `설치 프로그램을 실행하는 중…` → 다른 파일(`other.bin`)용 유효 서명을 제시 → `업데이트 파일의 서명이 올바르지 않아 설치를 중단했습니다.`(모의 아티팩트 GET 확인) → 매니페스트 제거 후 `다시 확인` → `릴리스 정보를 찾을 수 없습니다` → Esc로 모달 닫힘. 서버 요청 로그에서 `latest.json` 여러 회·`momsory_0.2.0_x64-setup.nsis.zip` 1회 확인, 스크린샷(최신/새 버전/다운로드/오류) 직접 확인. 실제 서명된 새 버전 NSIS 덮어쓰기 설치·재시작은 설치된 사본이 필요해 미실행
    - **스킨 도구**(디버그 + CDP + 스크린샷): responsive-tools 스킨(420×220, frame·inner·target-box·bars·root-status 앵커, `responsive: true`) → 기본 창에서 뷰포트 `767×336`(wrap `768×339`, 스크롤바 0), frame `10,10,747,296`, frame-bg 동일, 하단 고정 inner `30,226,240,64`, play-btn `226,242,40,40`, 우하단 고정 target-box `637,222,100,64`·라벨 `645,244,84,20`, root-status `12,312,300,16`, 재생목록 높이 339(=wrap 높이, 스테이지 692) 확인 → 창 외곽 1136×759 → 1440×900로 키우면 뷰포트 `1071×407`(wrap `1072×409.5`, 스크롤바 0), frame `10,10,1051,367`, inner `30,297,240,64`(y +71), play-btn `226,313`, target-box `941,293`, root-status `12,383`, 재생목록 409.5 → 원래 외곽 크기로 되돌리면 `767×336`·inner `30,226` 복원(스크롤바 0) → 스킨 메이커: 편집 미리보기 `420×220` 고정, 리소스 썸네일 3개(IMG·data:image·로드 완료), 템플릿 4종 목록 → `play-btn`을 캔버스에서 `target-box` 위로 합성 드래그: 드래그 중 칩 `놓으면 'target-box' 컨테이너로 이동`·target-box만 `.drop-target`(1개) → 드롭 시 부모 `↳ target-box`, 로컬 `[0,12,40,40]`, 절대 `[290,118,40,40]`, 들여쓰기 30px → Undo 1회로 `inner`·`[196,16,40,40]`·절대 `[226,126]` 복원, Redo로 재적용, 다시 Undo → 같은 컨테이너 안에서 (-30,-12) 드래그: 드롭 칩·강조 없음, `inner` 유지·`[166,4,40,40]` → `inner` 선택 후 템플릿 `seek-bar` 추가: 레이어 12→17, 컨테이너 `[0,12,240,40]`(300×40을 부모 240 폭으로 클램프·중앙), bg `[0,0,240,40]`, slider `[12,8,216,14]`(anchor left,top,right), position `[12,24,72,12]`, duration `[156,24,72,12]`(anchor right,top·align right), 들여쓰기 30/42px, Undo 1회로 제거·Redo 복원 → 저장 후 편집기 닫힘·토스트, 메인 렌더러 `.sk-container` 4개·`767×336` 유지, `skin.json`의 `responsive=true`·frame children `[frame-bg, inner, target-box, bars]`·inner children `[inner-bg, label, play-btn, seek-bar]`·seek-bar 자식 rect/바인딩·`skin validate` valid=true(elementCount 17) 확인 → 프리뷰 CLI 커스텀 픽스처(`--title "Custom <Track> & Co" --artist "테스트 아티스트" --album "Fixture Album" --duration 240 --position 2:05 --volume 0.3 --state paused`) PNG를 직접 열어 제목(이스케이프 포함)·한글 아티스트·`paused`·`2:05`/`4:00`·시크 52%·낮아진 볼륨 확인, JSON `fixture` 출력·잘못된 `--duration 1:75`/`--volume 1.5` 종료 코드 2. 스크린샷으로 편집기 드래그 강조·템플릿·반응형(1120/1440)·저장 후 메인 확인
  - 10차(스캔 진행률/취소 + 사용자 템플릿 + SMTC + 릴리스 매니페스트):
    - **스캔 진행률/취소/재개**: 3000 WAV(30×100) 콜드 실행 → 첫 진행 스냅샷 `294 / 3000곡 · 10%`, 사이드바 `불러오는 중… 10%`·`294 / 3000곡`, Now Playing `294 / 3000곡 (10%)`, 진행률 바 `width:10%`·determinate, `스캔 취소` 버튼 확인·스크린샷 → 294에서 취소 클릭 → 스캔이 1484/3000에서 중단(`queue=1484`, `scanning=false`, `scanProgress=null`), 사이드바 `1484곡`, 목록 26행, 토스트 `스캔을 취소했습니다 (1484곡 불러옴)`, stderr `[scan] 초기 스캔 취소: 1484/3000곡 (+1484 -0 ~0)`·스크린샷 → 재실행(부분 인덱스 유지) 시 진행 `444 / 3000곡 · 15%` 표시 후 `3000/3000곡` 완료, 사이드바 `3000곡`, stderr `[scan] 초기 스캔 완료: 3000/3000곡 (+3000 -0 ~0)`·스크린샷. (취소 클릭 후 1484까지 진행된 것은 테스트 스크린샷 캡처 지연 동안 워커가 계속 태그를 읽었기 때문이며, 취소는 다음 파일 경계에서 즉시 반영됨)
    - **사용자 템플릿(심볼)**: responsive-tools 편집기에서 `target-box` 선택 → `컨테이너를 템플릿으로 저장` 클릭 시 인라인 행이 열리고 이름이 `target-box`로 채워짐 → `Drop Box`로 변경·저장 → 템플릿 셀렉트에 `사용자 템플릿 (심볼)` 그룹과 `★ Drop Box`(`custom:Drop Box`) 추가·선택, 상태 노트 `사용자 템플릿 'Drop Box' 저장됨…`, `get_state`/`settings.json`의 `customTemplates` 1개(`Container`, rect `280,96,100,64`, children `target-bg,target-label`) 확인 → `background` 선택 후 커스텀 템플릿 삽입: 레이어 12→15, 루트 중앙 `[160,78,100,64]`, 새 id `target-box-copy`·자식 `target-bg-copy`/`target-label-copy`, 들여쓰기 6px/18px, Undo 1회로 레이어 12·복제본 제거, Redo로 복원 → 템플릿 선택 후 `템플릿 삭제`: 옵션 4개·선택 `track-card`·삭제 버튼 숨김·노트 `삭제됨`, state/settings `customTemplates` 0개, 삽입된 복제본은 유지 → 저장·적용 시 편집기 닫힘, 메인 렌더러 `.sk-container` 4개, 저장된 `skin.json` 루트 `[background, frame, root-status, target-box-copy]`·복제본 rect `[160,78,100,64]`·자식 `[target-bg-copy, target-label-copy]`, `skin validate` valid=true(elementCount 15) 확인·스크린샷(편집기/메인) 확인
    - **SMTC 버튼·썸네일 캐시**: Alpha/Beta 5초 WAV 2곡(같은 폴더, 커버 없음) 대기열 → Alpha 재생: `[smtc] 커버 로드: …smtc-cover.png` 1회, `트랙: Alpha — 알 수 없음 | 커버: 대체 아이콘`, `버튼 play=0 pause=1 stop=1 next/prev=1 seek=1` → 다음 곡(Beta): `커버 캐시 재사용` 로그, `트랙: Beta — 알 수 없음 | 커버: 대체 아이콘`, 커버 로드 여전히 1회 → 정지: 메타데이터 유지(`트랙: Beta`), `버튼 play=1 pause=0 stop=0 next/prev=1 seek=0` → `remove_track`으로 대기열을 비우면 `트랙 없음 (메타데이터 지움)`·`버튼 play=0 pause=0 stop=0 next/prev=0 seek=0`. 스크린샷으로 Beta 재생·목록 확인
    - **릴리스 매니페스트 도구**: 실제 릴리스 산출물(`momsory_0.1.0_x64-setup.exe` + `.exe.sig`)로 `scripts/make-latest-json.ps1 -Version 0.1.0 -Tag v0.1.0 -Repo test-owner/momsory …` 실행 → `version/notes/pub_date/platforms.windows-x86_64.{signature,url}` JSON 생성 확인(signature 436자가 `.exe.sig` 내용과 일치, URL `https://github.com/test-owner/momsory/releases/download/v0.1.0/momsory_0.1.0_x64-setup.exe`). 실제 GitHub Actions 실행은 11차에서 검증
  - 11차(GitHub 공개 배포 + 실 HTTPS 업데이트 확인):
    - `gh repo create zagk/momsory --public` → 첫 커밋 `cad92c7`(100개 파일, 1.20MB, `keys/`·`node_modules`·`target`·`dist` 미포함 확인, 원격 `contents/keys` 404) 푸시 → `gh secret set TAURI_SIGNING_PRIVATE_KEY`(키 파일 리다이렉트 입력) 등록 → `v0.1.0` 태그 푸시로 Release 워크플로 실행(러너에서 태그↔버전 일치·엔드포인트 치환·`npm ci`·서명 빌드·`latest.json` 생성·`gh release create` 모두 성공, 약 19분 45초; `actions/checkout@v4`·`setup-node@v4` Node 20 deprecation 경고만 존재)
    - 공개 릴리스 `v0.1.0`(draft=false, prerelease=false, <https://github.com/zagk/momsory/releases/tag/v0.1.0>): 자산 `latest.json` 1,066B·`momsory_0.1.0_x64-setup.exe` 8,353,377B·`.exe.sig` 436B. `Invoke-RestMethod https://github.com/zagk/momsory/releases/latest/download/latest.json` → `version=0.1.0`, 플랫폼 URL `https://github.com/zagk/momsory/releases/download/v0.1.0/momsory_0.1.0_x64-setup.exe`, 서명 436자가 릴리스 `.exe.sig`와 일치
    - 실제 엔드포인트가 내장된 릴리스 빌드(`target\release\momsory.exe`, 31.08MB, 바이너리에서 `https://github.com/zagk/momsory/releases/latest/download/latest.json`·공개 키 문자열 확인) 실행 → CDP로 **업데이트** 버튼 클릭 → 모달 `최신 버전을 사용 중입니다`·`현재 버전 v0.1.0`·오류 없음·버튼 `다시 확인`/`닫기` 확인(실제 GitHub HTTPS 응답), Esc·`Ctrl+Q` 정상 종료. 릴리스 모달 스크린샷은 디버그 E2E(9차)에서 확인
  - 12차(옵션 패널 + 라이브러리/재생목록 보기 3종 + 음악 폴더 관리): 실제 커버 PNG/JPG(빨강·파랑·초록)와 커버 없는 폴더 1개, 총 6곡(4폴더) 픽스처 + 디버그 빌드 + CDP + 스크린샷:
    - 사이드바 재구성: 풋터에 `Space` 힌트와 `옵션` 버튼만 남고 기존 플러그인·환경 설정·스킨·업데이트 영역 제거 확인. 라이브러리 헤더에 3개 아이콘 토글(`리스트형`, `섬네일 그리드`, `섬네일 리스트형`), 재생목록 헤더에도 동일한 3개 아이콘 토글 추가 확인(기본 둘 다 리스트형)
    - 라이브러리 사각 그리드: 4개 폴더 타일(2열 정사각 커버), 실제 커버 3개(`blob:` 이미지) + 커버 없는 폴더 1개는 CoverImage 폴백, 배지 `2곡/2곡/1곡/1곡`, 폴더명 `01 Red…04 No Cover`, 활성 아이콘·`settings.json` `libraryView=grid` 확인·스크린샷 → 첫 타일 클릭 시 `Red One.wav` 재생·타일 현재 강조 확인
    - 라이브러리 썸네일 리스트형: 가로 행 4개, 커버 배경 이미지 3개 + 폴백 1개, 배경 위 폴더명과 `2곡 · 0:02` 등 부제, 활성 아이콘·`libraryView=thumbnail` 확인·스크린샷
    - 재생목록: 기존 갤러리(4카드·`4개 폴더`) 유지 확인 → 새 섬네일 리스트형: 6행(행 배경 커버 이미지 5 + 폴백 1, 어두운 그라데이션 6), 제목 `[Red One, Red Two, Blue One, Blue Two, Green Solo, No Cover Song]`, 각 행 아티스트 표시, 3번째 행 클릭 시 `Blue One.wav` 재생·현재 행 강조, `playlistView=thumbnail` 저장·스크린샷 → 리스트형으로 복귀 시 두 설정 모두 `list`
    - 옵션 모달: 섹션 `[음악 폴더, 환경 설정, 스킨, 플러그인 · 업데이트]`, 소스 1개 표시, `음악 폴더 추가` 버튼, 스위치 `[자동 시작 off, 폴더 감시 on]`, 스킨 `default`/`편집`, 플러그인 `0/2 사용`·업데이트 `v0.1.0`, 메타 `현재 6곡 · 음악 폴더 1개` 확인·스크린샷 → 폴더 감시 스위치 off 시 `watchFolders=false` 저장 → 스킨 `classic-demo` 선택 시 스킨 렌더러 표시·`skin=classic-demo`, `default` 복귀 → `편집` 클릭 시 옵션 닫힘+스킨 메이커 열림 → 플러그인 엔트리 → 플러그인 관리자 열림 → 업데이트 엔트리 → 실제 GitHub HTTPS 조회로 `최신 버전을 사용 중입니다 · 현재 버전 v0.1.0` 확인
    - 음악 폴더 제거/추가: 옵션에서 소스 ✕ → 큐 0·소스 0·사이드바 빈 상태·`settings.json` `sources=[]` 확인 → `add_paths`(폴더 선택 다이얼로그와 동일 경로)로 폴더 추가 → 6곡이 4폴더로 자동 인식·소스 1개 등록·`현재 6곡 · 음악 폴더 1개` 확인. Esc로 옵션 닫힘, 정상 종료. (E2E 중 발견한 `remove_source` verbatim 경로 불일치와 SMTC 커버 `\\?\` 경로 거부 버그를 수정하고 각각 단위/통합 테스트 추가)
    - 검증 중 사용자 기존 설정(`%APPDATA%\com.momsory.desktop`)은 백업 후 원상 복구됨
  - 13차(라이브러리 너비 드래그 + 메이슨리 그리드 보기 + 상단 폴더 추가 버튼 제거): 같은 6곡·4폴더 픽스처 + CDP + 스크린샷:
    - 사이드바 상단 `음악 폴더 추가` 버튼 제거 확인(옵션 버튼·모달의 추가 버튼은 유지), 기본 너비 310px·핸들 `col-resize` 커서, 재생목록 보기 토글 4개(`리스트형, 섬네일 그리드, 섬네일 리스트형, 메이슨리 그리드`) 확인
    - 핸들 드래그: +120 → 드래그 중 430px·`stage` 768→648px·`libraryWidth=430` 저장, -1000 → 220px 클램프, +1500 → 560px 클램프, 더블클릭 → 310px 초기화. 400px로 맞춘 뒤 재시작 시 사이드바 400px·`state.libraryWidth=400` 복원
    - 메이슨리(3열): `[01 Red:2곡] [02 Blue:5곡] [03 Green:1곡, 04 No Cover:3곡]`로 가장 짧은 열 우선 배치, 4카드 합계 11곡 행 전체 표시(내부 `max-height` 없음·`overflow-y: visible`·잘림 0), 커버 3 + 폴백 1·배지 `2/5/1/3곡`, 헤더 `4개 폴더 · 3열`, `playlistView=masonry` 저장. 카드 안 `Blue 3` 클릭 → `Blue 3.wav` 재생·현재 카드/행 강조
    - 라이브러리 310px에서 560px로 드래그(스테이지 518px) → 메이슨리 2열 `[01 Red, 03 Green] [02 Blue, 04 No Cover]`·`4개 폴더 · 2열`로 즉시 재배치·잘림 0. 기존 갤러리 보기 4카드 정상, 리스트형 복귀 확인
    - 검증 중 사용자 기존 설정(`%APPDATA%\com.momsory.desktop`)은 백업 후 원상 복구됨
  - 14차(폴더별 리스트 그룹·접기 + 앨범당 사진 한 장 썸네일 리스트 + 종료 시 트레이 + 화면 설정): 6곡·4폴더 픽스처 + 101곡·4폴더 가상화 픽스처, CDP + WM_CLOSE + 스크린샷:
    - 리스트형: 4개 그룹 헤더(`01 Red, 02 Blue, 03 Green, 04 No Cover`, 38px, `N곡 · 총 길이`), 첫 행 오프셋 70px(헤더 32 + 그룹 38)·행 높이 46px. `02 Blue` 접기 → 5곡 숨김(6행), `Blue 3` 검색 시 일치 그룹만 펼쳐 1행 표시, 검색 해제 시 접힘 유지(6행), 다시 펼침 → 11행, 그룹 내 `Blue 3` 클릭 재생·강조 확인
    - 섬네일 리스트형: 4개 앨범 블록(`01 Red 148px / 02 Blue 310px / 03 Green 94px / 04 No Cover 202px`, 캔버스 800px), 앨범당 `.tl-album-bg` 1개(전체 4개, 기존 행별 `.tl-bg`/`.tl-shade` 0개)와 커버 이미지 3 + 폴백 1, 헤더 34px 아래 행 54px 간격, 앨범 안 `Blue 3` 클릭 재생·앨범/행 강조 확인
    - 옵션: 섹션 `[음악 폴더, 환경 설정, 화면 설정, 스킨, 플러그인 · 업데이트]`, 스위치 `[자동 시작 off, 종료 시 트레이 on, 폴더 감시 on]`, 화면 설정 카드 2개(라이브러리/재생목록)에 썸네일(60~160%)·앨범 제목 크기(10~24px)+색·노래 목록 크기(9~22px)+색 확인·스크린샷
    - 화면 설정 반영: 라이브러리(썸네일 150%, 제목 17px `#ffe066`, 노래 15px `#99ff99`)·재생목록(썸네일 140%, 제목 18px `#ff66aa`, 노래 16px `#66ddff`) 입력 → `settings.json` 저장, 썸네일 리스트형 제목/노래/행 76px·헤더 36px·앨범 높이 194/422/118/270·캔버스 1050px, 갤러리 2열, 메이슨리 2열, 리스트 그룹 제목/행 스타일, 라이브러리 그리드 1열(310px)·썸네일 리스트 84px 행·리스트 제목/곡 스타일 확인·스크린샷 → `기본값` 버튼으로 상태·설정·계산 스타일 복원
    - 종료 시 트레이: 토글 off → `closeToTray=false` 저장·`[tray] 트레이 아이콘 제거` 로그, 창에 WM_CLOSE 보내면 프로세스 완전 종료. 꺼진 상태로 재실행 → `closeToTray=false` 복원·트레이 생성 로그 없음. 토글 on → 저장·`[tray] 트레이 아이콘 표시` 로그, WM_CLOSE 시 프로세스 유지·창 숨김(visible=false), 두 번째 실행으로 창 복원(단일 인스턴스), `Ctrl+Q`로 완전 종료 확인
    - 가상화(101곡): 리스트형은 상단 14행만 렌더(전체 높이 4830px), 중간 스크롤 시 `02 Mid` 행만 정확한 오프셋으로 25행 렌더, 하단에서 `04 Last`·`Last 6`(오프셋 4784px) 표시, `01 Big` 접기 시 높이 2990px로 축소, 가상 행에서 포인터 드래그 재정렬 동작. 썸네일 리스트형은 캔버스 5660px·상단 `01 Big` 13행만 렌더, 중간(5000px)에서 `03 Small`+`04 Last`만 렌더(각 1개 배경 사진), 하단에서 `04 Last` 6행 완전 표시·`Last 6` 재생 확인
    - 검증 중 사용자 기존 설정(`%APPDATA%\com.momsory.desktop`)은 백업 후 원상 복구됨
  - 15차(상단 타이틀 바 제거 + 풋터 텍스트 삭제 + 곡 우클릭 색 변경 + 조절바 더블클릭 초기화): 6곡·4폴더 픽스처 + CDP + Win32 + 데스크톱/페이지 스크린샷:
    - 테두리 없는 창: `decorations:false`로 외곽 1136×729 vs 클라이언트 1120×720(9px 프레임만, 타이틀 캡션 높이 없음)·`WS_THICKFRAME` 유지 확인, 데스크톱 스크린샷에서 OS 타이틀 바 없이 사이드바 브랜드 헤더에 드래그 영역(`data-tauri-drag-region`)과 `─`(최소화)·`✕`(닫기) 버튼 표시. 커스텀 최소화 클릭 → `IsIconic=true` → Win32 복원 정상. 풋터는 `옵션` 버튼만 남고 `Space` 힌트/`kbd` 제거 확인
    - 곡 우클릭: 리스트행 `Red 1` 우클릭 → `color:preventDefault`(재생 시작 안 함, `status=stopped`), 커서 위치(499,462)에 `색 변경` 팝업(236px, 프리셋 9개 `[기본,빨강,주황,노랑,초록,청록,파랑,보라,분홍]`, 직접 선택 색상 입력) 표시·스크린샷. `빨강` 선택 → 리스트 행·사이드바 행 배경 `rgb(122,43,58)`·`--track-bg:#7a2b3a`·`settings.json` `trackColors[Track.id]=#7a2b3a`. `Red 2`는 직접 선택 `#123456` 입력 중 라이브 반영(`rgb(18,52,86)`, 팝업 유지), 바깥 클릭과 Esc 닫기 확인
    - 뷰별 색상: 섬네일 리스트형 `Blue 3` → 보라 `#523a86`(사진 위 행 배경 `rgb(82,58,134)`), 갤러리 `Red 2` → 초록 `#245f43`(카드 곡 행 `rgb(36,95,67)`·스크린샷), 리스트 복귀 시 커스텀 배경 3행·`trackColors` 3개 저장 확인. 재실행 후 `closeToTray=false`와 함께 3곡 색이 복원(리스트 3행·사이드바 3행 `rgb(122,43,58)/rgb(36,95,67)/rgb(82,58,134)`)되는지 확인
    - 조절바 더블클릭: 재생목록 썸네일 140→더블클릭 시 100(제목 18·노래 16·라이브러리 값 유지), 제목 18→13, 노래 16→12.5, 라이브러리 제목 18→13·썸네일 150→100 각각 해당 슬라이더만 초기화·`settings.json` 저장·DOM 입력값 `[100,13,12.5,100,13,12.5]` 확인
    - 커스텀 `✕` 닫기 버튼: `종료 시 트레이` 켜짐 → 프로세스 유지·창 숨김, 두 번째 실행으로 창 복원. 옵션에서 트레이 끄고 `✕` 클릭 → 프로세스 완전 종료. 재실행(`closeToTray=false`) 후 `✕` 클릭 → 즉시 종료 확인
    - 검증 중 사용자 기존 설정(`%APPDATA%\com.momsory.desktop`)은 백업 후 원상 복구됨
  - 16차(설정 저장 위치 옵션 + 삭제 시 확인/휴지통 이동): 6곡·4폴더 픽스처 + CDP + 실제 Windows 휴지통(Shell `NameSpace(10)`) 확인 + 스크린샷:
    - 옵션 기본값: 섹션 `[음악 폴더, 환경 설정, 화면 설정, 설정 저장, 스킨, 플러그인 · 업데이트]`, 스위치 `[자동 시작 off, 종료 시 트레이 on, 삭제 시 확인 on, 폴더 감시 on]`, `설정 저장` 섹션에 `실행 파일과 같은 폴더에 저장` off·배지 `앱 데이터 폴더`·경로 `C:\Users\zagk\AppData\Roaming\com.momsory.desktop` 표시·스크린샷
    - 삭제 확인(기본 켜짐): 리스트 `Red 1` ✕ → `alertdialog` `곡 삭제` (`“Red 1” 곡 파일을 휴지통으로 이동할까요?`, `01 Red/Red 1.wav`, Windows 휴지통 복원 안내, 주 버튼 `휴지통으로 이동`에 기본 포커스, 재생 시작 안 함) 확인·스크린샷 → `취소` 시 11곡·파일 유지, `Esc` 취소 유지. 다시 ✕ → `휴지통으로 이동` 클릭 → 큐 10·`Red 1.wav` 원본 사라짐·휴지통 항목 0→1·`excludedTracks` 0·토스트 `휴지통으로 이동: Red 1`
    - `삭제 시 확인` off 저장 → `Red 2` ✕ 시 확인 창 없이 큐 9·`Red 2.wav` 휴지통 0→1·토스트 확인 후 다시 on. 갤러리 카드 `03 Green` ✕ → `폴더 삭제` 확인 창(`03 Green` 폴더의 1곡 파일…, 기본 주 버튼) → `Green 1.wav` 휴지통 0→1·카드 `[02 Blue, 04 No Cover]`·큐 8
    - 설정 저장: 스위치 on → `state.portable=true`, `storageDir=G:\Default Project\momsory\target\debug`, 실행 파일 폴더에 `settings.json`(소스 1개 포함)·`library-index.sqlite3` 생성·배지 `실행 파일 폴더`·스위치 checked 확인·스크린샷. 휴대용 중 `종료 시 트레이` off → exe `settings.json`은 `closeToTray=false`, 앱 데이터 사본은 그대로 → `Ctrl+Q` 종료 → 재실행 시 `portable=true`·같은 `storageDir`·큐 8·`closeToTray=false` 자동 복원. 스위치 off → `storageDir`가 앱 데이터로 돌아오고 실행 파일 폴더의 `settings.json`·`library-index.sqlite3` 제거, 앱 데이터에 최신 설정(`closeToTray=false`)·인덱스 복원·배지 `앱 데이터 폴더`·큐 8 확인
    - 음악 폴더 ✕: `음악 폴더 제외` 확인 창(일반 톤, `음악 파일은 삭제되지 않고 라이브러리에서만 제외됩니다.`, 주 버튼 `라이브러리에서 제거`) → 취소 시 소스 1·큐 8 유지 → 확인 시 소스 0·큐 0이지만 `Blue 1.wav` 등 파일은 디스크에 유지 확인
    - 검증 중 사용자 기존 설정(`%APPDATA%\com.momsory.desktop`)과 실행 파일 폴더의 저장 파일 유무는 백업 후 원상 복구됨
  - 17차(Now Playing 상단 드래그 바/삭제·-·x + 색 지정 곡만 보기 + 삭제 토글 재구성): 6곡·4폴더 픽스처 + CDP + Win32 + 실제 Windows 휴지통 확인 + 스크린샷:
    - Now Playing 상단 바: 패널 `(338,14 768×172)`, 왼쪽 `삭제` 버튼(곡 없을 때 비활성, 재생 중 활성), 오른쪽 `[창 최소화, 창 닫기]` 버튼(각 x=1050/1075, y=18) 확인. 패널·상단 드래그 영역·커버·제목/정보·바이닐·스펙트럼에 `data-tauri-drag-region`(초기 11개, 재생 중 15개) 부여 확인
    - 옵션 기본값: 스위치 `[자동 시작 off, 종료 시 트레이 on, 삭제 시 확인 on, 삭제 시 휴지통으로 이동 off, 폴더 감시 on, 실행 파일과 같은 폴더에 저장 off]`, `삭제 시 확인` 설명은 확인 메시지 전용, `삭제 시 휴지통으로 이동` 설명은 목록만/휴지통 구분
    - 색 지정 곡만 보기: 검색창 안에서 팔레트 아이콘 `색 지정한 곡만 보기`가 북마크 아이콘 바로 왼쪽(x 961–983 vs 985–1007)에 위치. 색 지정 곡이 없을 때 켜면 `0/11`·`색을 지정한 곡이 없습니다` 안내. `Red 2`(빨강)·`Blue 3`(파랑) 색 지정 후 켜면 두 곡만 표시(`2/11`, 배경 `rgb(122,43,58)`/`rgb(39,76,138)`, 그룹 `01 Red, 02 Blue`, 드래그 재정렬 비활성)·스크린샷. 검색 `Blue` → `Blue 3` 1곡, `Green` → `“Green” 검색 결과 중 색을 지정한 곡이 없습니다.` 안내. 섬네일 리스트형에서도 `01 Red, 02 Blue` 2앨범·2행만 표시. 끄면 11곡 복귀
    - Now Playing `삭제`(기본: 확인 on·휴지통 off): `Red 1` 재생 중 `삭제` 클릭 → `곡 삭제` 확인 창(`“Red 1” 곡을 재생목록에서 삭제할까요?`, 안내 `파일은 삭제되지 않고 재생목록에서만 제거됩니다.`, 주 버튼 `삭제` 기본 포커스)·스크린샷. 취소 시 재생·11곡·파일 유지 → 다시 확인 시 큐 10·재생 정지·`Red 1.wav` 파일 유지·`excludedTracks` 1개·토스트 `재생목록에서 삭제: Red 1`·Now Playing 삭제 버튼 비활성화
    - 리스트 `Red 2` ✕(휴지통 off) → 목록에서만 제거(파일 유지, `excludedTracks` 2, 휴지통 개수 변화 없음). 옵션에서 `삭제 시 휴지통으로 이동` on 저장 → `Blue 1` ✕ 확인 창이 `“Blue 1” 곡 파일을 삭제할까요?`·`Windows 휴지통으로 이동하며…` 안내·주 버튼 `삭제`·스크린샷 → 큐 8·파일 제거·휴지통 0→1·`excludedTracks` 2 유지·토스트 `휴지통으로 이동: Blue 1`
    - `삭제 시 확인` off(휴지통 on) 저장 → `Blue 2` ✕ 시 확인 창 없이 즉시 큐 7·휴지통 0→1·토스트 `휴지통으로 이동: Blue 2`. 확인 다시 on → 갤러리 `04 No Cover` 카드 ✕ → `“04 No Cover” 폴더의 3곡 파일을 삭제할까요?` 확인 창(일반 경로 표시) → 3파일 휴지통 이동·큐 4·카드 `[02 Blue, 03 Green]` 확인
    - Now Playing 우측 `─` 클릭 → `IsIconic=true` 후 Win32 복원, `✕` 클릭(종료 시 트레이 on) → 프로세스 유지·창 숨김 → 두 번째 실행으로 복원 → `Ctrl+Q` 종료 확인. 검증 중 사용자 기존 설정·실행 파일 폴더 상태는 백업 후 원상 복구됨
  - 18차(더블클릭 최대화/복원 후 드래그 수정 + Now Playing 왼쪽 삭제 버튼 제거 + 우클릭 메뉴 삭제): 6곡·4폴더 픽스처 + CDP + Win32 실제 마우스 입력(`SetCursorPos`/`mouse_event`) + 스크린샷:
    - Now Playing 상단 바: `.np-delete` 0개, 패널 내 버튼 텍스트 없음, 상단 바 버튼은 `[창 최소화, 창 닫기]`뿐이며 왼쪽은 드래그 영역(`.np-topbar-drag`, x 351~1044)만 존재·오른쪽 버튼(x 1050/1075)·사이드바 브랜드 버튼 유지 확인·스크린샷
    - 우클릭 메뉴 `삭제`: 리스트 `Red 1` 우클릭 → 색상 스와치 9개 아래 구분선 + `삭제` 버튼(붉은 톤, `aria-label=곡 삭제`, `title`에 확인·휴지통 설정 안내)·스크린샷 → 클릭 시 메뉴 닫힘·확인 창(`“Red 1” 곡을 재생목록에서 삭제할까요?`, 목록만 안내, 주 버튼 `삭제` 기본 포커스) → 취소 시 6곡·파일 유지, 다시 확인 시 5곡·`Red 1.wav` 유지·`excludedTracks` 1·토스트 `재생목록에서 삭제: Red 1`
    - 사이드바 트리 `Blue 1` 우클릭 메뉴 `삭제`(휴지통 on): 확인 창 `“Blue 1” 곡 파일을 삭제할까요?`+휴지통 안내 → 확인 시 `Blue 1.wav` 제거·휴지통 2→3·`excludedTracks` 1 유지
    - 더블클릭/드래그: 실제 마우스 더블클릭(Now Playing 드래그 영역) → 최대화(`IsZoomed=true`, 창 `-8,-8 2576×1408`) → 0.75초 후 다시 더블클릭 → 원위치 복원(`720,336 1136×729`) → **바로** 실제 마우스로 드래그(+74,+46) → 창이 정확히 `(794,382)`로 이동(+74,+46). 이어서 사이드바 브랜드 헤더 드래그(-48,+28) → `(746,410)`로 이동 확인 후 `Ctrl+Q` 종료. 사용자 기존 설정은 백업 후 원상 복구됨
  - 19차(내장 Odyssey Synth 스킨 — 최초 680×252 반응형 시안, 20차에서 560×236 고정으로 대체): `skin validate`(valid, 40요소) + `skin preview`(680×252 / 768×300 PNG 확인) + 디버그 앱 6곡·4폴더 픽스처 + CDP + 스크린샷:
    - 옵션 스킨 드롭다운 `[default=Modern (기본), classic-demo=Classic Demo, odyssey=Odyssey Synth]` 확인·스크린샷 → `odyssey` 선택 시 `activeSkin=odyssey`, 스킨 목록에 내장 `Odyssey Synth` 포함
    - 렌더 DOM: `.skin-wrap.responsive` 뷰포트 767×336(기본 창), 가로 오버플로 0, 이미지 11개(9-slice 모듈 4개는 `.nine` div) 정상 로드, 커버 슬롯 + 스펙트럼 캔버스, 키캡 버튼 7개(`이전 곡, 재생/일시정지, 다음 곡, 정지, 셔플, 반복 모드, 이퀄라이저`)와 슬라이더 2개(`seek`, `volume`), 패널 라벨(`PROGRAM DISPLAY`·`VOICE / PROGRAM`·`ENVELOPE / TRANSPORT`·`OUTPUT / VCA`·`MASTER VOLUME`·`MOMSORY · ODYSSEY · MODEL 2813`)·빈 상태 텍스트 확인·스크린샷
    - `Red 1` 재생 → 스킨 제목/파일명·커버(및 pause 아이콘)·시크 슬라이더 갱신 확인·스크린샷. `재생/일시정지` 일시정지→재개, `다음 곡` → `Red 2.wav`, `정지` → stopped, `셔플` on/off + active 표시, `반복 모드` → `all` + active, `이퀄라이저` → EQ 패널 열기/닫기, 볼륨 슬라이더 25% 클릭 → `volume≈0.25` 확인
    - 반응형: (19차 당시) 라이브러리 310→220px 드래그(스테이지 확장) 시 뷰포트 767×336 → 857×336(+90), 오버플로 0·이미지 12개(커버 포함) 유지·스크린샷 → 더블클릭으로 310px 복원 → 767×336. 라이브러리 430px(스테이지 648 < 선언 680)에서는 뷰포트 680px 최소 폭 유지·가로 스크롤 32px(왜곡 없음)·스크린샷. `Ctrl+Q` 종료 후 사용자 설정 원상 복구
  - 20차(Odyssey 스킨 560×236 고정 + 라이브러리·재생목록 등 크롬 테마 연동): `skin validate`(valid, 40요소) + `skin preview` 560×236 PNG + 디버그 앱 6곡·4폴더 픽스처 + CDP + 스크린샷:
    - 크기: 스킨 뷰포트가 Classic Demo와 동일한 **560×236 고정**(`skin-wrap`에 `responsive` 없음, 기본 창에서 wrapW=768)이며 세로로 늘어나지 않음 확인. 라이브러리를 220px로 줄여 스테이지가 858px로 넓어져도 뷰포트 560×236 유지·오버플로 0. 이미지 11개(9-slice 모듈 4개는 `.nine`)·버튼 7개·슬라이더 2개(`seek`,`volume`)·스펙트럼·커버(재생 시 12번째 이미지)·패널 라벨·빈 상태 텍스트 확인
    - 크롬 테마: App 루트 `data-skin=odyssey`. 사이드바 크림 패널(보더 `rgb(61,52,46)`), 브랜드/폴더 제목 `rgb(43,37,35)`, 곡 목록 `rgb(81,70,61)`, 보기 토글 다크 웰 `rgb(44,37,33)` + 활성 오렌지 `rgb(216,105,44)`, 옵션 버튼 다크 키캡. 라이브러리 그리드 타일 `rgb(246,241,230)`·제목 잉크·메타 muted 확인
    - 재생목록: 패널 `rgb(241,236,224)`, 헤더 제목 잉크·카운트/보기 토글/정렬·M3U·검색 입력 다크 웰 `rgb(44,37,33)` + 활성 오렌지, 리스트 헤더 `rgb(231,224,209)`·그룹 헤더 `rgb(230,223,208)`·곡 제목 `rgb(81,70,61)`/파일명·시간 muted 확인. 갤러리/메이슨리 카드 `rgb(246,241,230)` + 잉크 제목, 우클릭으로 빨강 배경을 지정한 곡은 `rgb(122,43,58)` 배경에 밝은 글자 `rgb(244,248,253)` 유지. 썸네일 리스트형은 다크 사진 카드 `rgb(22,27,31)`(제목 `rgb(255,244,220)`·행 제목/서브/시간 밝은 색)로 크림 패널 위에 표시
    - 옵션 모달(카드 `rgb(241,236,224)`·섹션 `rgb(250,246,237)`), 삭제 확인 창(카드 크림·제목 잉크·디테일 `rgb(255,250,240)`·취소 버튼 `rgb(230,223,209)`·주 버튼 오렌지/레드 그라데이션), 곡 우클릭 메뉴(크림 메뉴·타이틀 `rgb(168,67,31)`·삭제 행 `rgb(165,52,42)`), 토스트까지 크림 테마 적용 확인·스크린샷(메인·옵션·갤러리·썸네일·메뉴·확인 창)
    - 동작: `Red 1` 재생 시 스킨 커버/제목/파일명·pause 아이콘 갱신, 일시정지/재개/다음(`Red 2.wav`)/정지, 셔플·반복(`all`)·EQ 패널 열기/닫기·볼륨 25% 클릭 모두 정상. Modern으로 되돌리면 `data-skin=default`·재생목록 다크 `rgb(18,24,32)`·옵션 다크 `rgb(17,24,33)`로 복귀. 사용자 설정은 백업 후 원상 복구
  - 21차(모든 스킨 responsive 기본값 true·Odyssey 가로 반응형·스킨 `chrome` 프리셋/스킨 메이커 구조·스킨 상단 드래그 창 이동): `skin validate`(odyssey 40요소·classic-demo 17요소 valid) + `skin preview`(odyssey 560×236, 768×236 PNG; classic-demo 768×236 PNG 확인) + `cargo test --workspace` 73개 + 디버그 앱 6곡·4폴더(커버 3장·Red 1 20초) 픽스처 + CDP + 실제 Win32 마우스 입력 + 스크린샷:
    - 활성화: 스킨 드롭다운 `[default=Modern (기본), classic-demo=Classic Demo, odyssey=Odyssey Synth]`, `odyssey` 선택 후 App 루트 `data-skin=odyssey`·`data-chrome=odyssey`, 옵션 모달 크림 테마(`rgb(241,236,224)`/`rgb(250,246,237)`)
    - 반응형(기본 767×236): `.skin-wrap.responsive`·wrapW=768·오버플로 0, 뷰포트 **767×236**(세로 236 고정), 40개 자식 좌표 `bg=[0,0,767,236]`, `mod-program=[148,12,455,86]`, `mod-transport=[148,106,455,94]`, `mod-output=[613,12,82,188]`, `mod-faders=[703,12,52,188]`, `title=[158,31,433,26]`, `seek=[200,127,347,14]`, `brand=[635,214,120,16]` 확인. 이미지 11/11(9-slice `.nine` 4개 포함)·버튼 7개·슬라이더 2개(`seek`,`volume`)·스펙트럼·`.skin-viewport[data-tauri-drag-region=true]`·슬라이더 `data-tauri-drag-region=false` 확인
    - 라이브러리 220px로 확장: 뷰포트 **857×236**·오버플로 0, `mod-program=[148,12,545,86]`, `mod-output=[703,12,82,188]`, `mod-faders=[793,12,52,188]`, `title=[158,31,523,26]`, `seek=[200,127,437,14]`로 늘어나고 우측 모듈 고정·더블클릭 복귀 시 767×236·스크린샷(`r21-wide-odyssey.png`) 확인
    - 크롬 프리셋(Odyssey): `data-chrome=odyssey`에서 사이드바 보더 `rgb(61,52,46)`·폴더 제목 `rgb(43,37,35)`, 보기 토글 활성 `rgb(216,105,44)`, 옵션 버튼 `rgb(44,37,33)`, 재생목록 `rgb(241,236,224)`, 헤더행 `rgb(231,224,209)`, 그룹행 `rgb(230,223,208)`, 곡 제목 `rgb(81,70,61)`, 검색 입력 `rgb(44,37,33)`, 보기 토글 활성 오렌지 확인(20차에서 확인한 갤러리/메이슨리/썸네일/확인창/메뉴/토스트 포함 크롬 테마 CSS는 `data-chrome` 셀렉터로 전환)
    - 재생 바인딩: 리스트 `Red 1` 클릭 → 재생 중 스킨 커버(이미지 12/12)·제목/파일명·pause 아이콘 갱신·767×236 유지·스크린샷(`r21-playing.png`)
    - **실제 마우스 드래그**: 스킨 상단 페이퍼 여백(클라이언트 `638,21`)에서 `mouse_event` 다운→(+60,+40) 이동→업 → 창 `720,336,1856,1065` → `780,376,1916,1105`(정확히 +60,+40). 이어 볼륨 슬라이더 25% 지점 실제 클릭 → `volume=0.25`·창 이동 없음, 재생/일시정지 키 실제 클릭 → `paused`·창 이동 없음(드래그 영역이 버튼/슬라이더를 가로채지 않음), DOM 클릭으로 재개→정지 정상
    - Classic Demo 기본 반응형: `classic-demo` 선택 시 `data-chrome=default`·재생목록 다크 `rgb(18,24,32)`, `.skin-wrap.responsive` 뷰포트 **767×236**·오버플로 0, `bg=[0,0,767,236]`, `title=[144,34,603,30]`, `seek=[196,109,497,10]`, `play=[389.5,124,56,56]`(가로 가운데), `volume=[663,140,84,10]`·스크린샷(`r21-classic-wide.png`) 확인
    - 스킨 메이커 구조: Odyssey 활성 상태에서 스킨 메이커 열기 → `앱 크롬 테마` 셀렉트 값 `odyssey`, 옵션 `기본 (다크)`/`Odyssey (크림 페이퍼)`, `responsive` 체크박스 기본 체크(`checked=true`)·라벨 `기본 켜짐 · responsive` 확인. 편집 미리보기는 560×236 고정·스크린샷(`r21-skinmaker.png`), 다시 Modern으로 돌리면 `data-chrome=default`·재생목록 `rgb(18,24,32)`·옵션 `rgb(17,24,33)` 복귀, `Ctrl+Q` 정상 종료. 사용자 설정·인덱스·창 상태·실행 폴더 파일은 백업 후 원상 복구
  - 22차(휠 볼륨·폴더/곡 드래그 정렬·우클릭 해당 폴더로 가기·하단 패널 독·투명 창 — 하단 독과 `⋮⋮` 핸들은 23차에서 제목 드래그·NowPlaying 상단 아이콘으로 대체): `cargo test --workspace` 75개 + 디버그 앱 8곡·4폴더(`01 Alpha` 3, `02 Beta` 2, `03 Gamma` 2, `04 Delta` 1) 픽스처 + CDP + 실제 Win32 마우스 입력 + 스크린샷:
    - **투명 창**: CDP 스크린샷 알파 채널에서 창 바깥 패딩 `(6,6)` alpha=0·오른쪽 패딩 `(1114,400)` alpha=0, 패널 내부 `(60,60)` alpha=255 확인. 실행 중 패널 사이 여백 픽셀(화면 `1420,656`, 바깥 앵커 `720,336`)과 앱 종료 후 같은 지점 데스크톱 픽셀이 동일(255,255,255)해 실제로 데스크톱이 비치는 것 확인. 별도로 실제 마우스로 오른쪽 경계 -80px·아래 경계 +50px 네이티브 리사이즈 성공(투명+`shadow:false`에서도 `WS_THICKFRAME` 유지). `.now-playing[data-tauri-drag-region=true]` 확인
    - **모든 폴더 접기**: 리스트형 헤더의 `.collapse-all-btn`(`aria-label=모든 폴더 접기`, 활성) 클릭 → 4개 `.pl-group` 모두 `aria-expanded=false`·곡 행 0개·스크린샷(`r22-collapsed.png`). 갤러리 보기에서는 `disabled=true`(툴팁 `모든 폴더 접기는 리스트형에서만 사용할 수 있습니다`)로 클릭 무동작, 리스트형 복귀 시 접힘 상태 유지 확인 후 모두 펼침
    - **곡 드래그**: 첫 곡(`a1.wav`) 핸들에서 포인터 다운→둘째 곡 아래로 이동→업 → 큐 `[a2,a1,a3,b1,b2,g1,g2,d1]`로 변경·Rust 대기열 반영 확인
    - **폴더 드래그**: `03 Gamma` 그룹 핸들을 첫 그룹(`01 Alpha`) 위로 드래그 → 큐 `[g1,g2,a2,a1,a3,b1,b2,d1]`, 그룹 표시 순서 `[03 Gamma, 01 Alpha, 02 Beta, 04 Delta]`, 스크린샷(`r22-reordered.png`). 핸들은 폴더 4개·곡 8개에서 모두 렌더 확인
    - **우클릭 해당 폴더로 가기**: 첫 곡 우클릭 메뉴에 `해당 폴더로 가기` 버튼(라벨/텍스트 동일, 뷰포트 안, `삭제` 버튼 유지, 메뉴 높이 233px·스크린샷 `r22-menu.png`). 없는 경로 `reveal_in_explorer` 호출은 `경로를 찾을 수 없습니다` 오류로 거부. 실제 클릭 시 메뉴가 닫히고 탐색기 창 `03 Gamma`가 열리는 것 확인 후 그 창만 닫음
    - **휠 볼륨**: Modern Transport 볼륨 슬라이더(987,270)에서 CDP `mouseWheel deltaY=-100` → `volume=0.75`·표시 `75`, `+100` → `0.70`. Odyssey 볼륨 슬라이더(992,73)에서도 `-100` → `0.75`, `+100` → `0.70` 확인
    - **하단 패널 독**: 하단 중앙(centerX=560/1120, bottomGap=8)에 `[라이브러리 숨기기, 재생목록 숨기기]` 2버튼. 라이브러리 숨김 → `.sidebar` 제거·스테이지 `left 338→14`·폭 `768→1092`·버튼 `라이브러리 보이기`/`off` 강조, 다시 표시 → 원복. 재생목록 숨김 → `.playlist` 제거, 둘 다 숨긴 최소 화면에서도 독 유지·라벨 `[라이브러리 보이기, 재생목록 보이기]`·스크린샷(`r22-minimal.png`), 둘 다 복원 확인
    - **모든 스킨 드래그 기본 + 스킨 휠**: Odyssey 767×236·`data-tauri-drag-region=true`·`data-chrome=odyssey`·접기 버튼 활성, 실제 마우스로 스킨 상단 비대화 여백(클라이언트 `638,21`) 드래그 → 창 `720,336 → 756,358`(+36,+22). Classic Demo도 `responsive` 767×236·드래그 영역 `true`·`data-chrome=default`이며 실제 드래그 +24,+16으로 창 이동. Modern 복귀 후 `Ctrl+Q` 정상 종료, 사용자 설정·인덱스·창 상태·실행 폴더 파일 원상 복구
  - 23차(모든 폴더 접기/펼치기 토글·핸들 제거 후 제목 드래그·라이브러리 폴더 정렬·패널 토글을 NowPlaying 상단 바로 이동): 디버그 앱 8곡·4폴더 픽스처 + CDP + 스크린샷:
    - **패널 토글 위치/독 제거**: `.panel-dock`/`.stage-toggles`(Modern) 없음, `.np-topbar .panel-toggles` 2버튼(`라이브러리 숨기기`,`재생목록 숨기기`)이 NowPlaying 상단 바(`339,15`–`1105,45`) 안에서 창 컨트롤(`1050..1099`) 바로 왼쪽(`995..1044,18..42`)에 배치·스크린샷(`r23-modern.png`). 핸들(`.drag-handle,.group-handle`) DOM 0개 확인
    - **모든 폴더 접기 토글**: 1차 클릭 → 4개 폴더 모두 `aria-expanded=false`·곡 행 0·라벨 `모든 폴더 펼치기`, 2차 클릭 → 곡 행 8·모두 `aria-expanded=true`·라벨 `모든 폴더 접기`. 갤러리 보기에서는 `disabled=true`
    - **재생목록 제목 드래그**: `03 Gamma` 폴더 **제목**(`SPAN.pl-group-title`)을 끌어 첫 그룹 위로 → 큐 `[g1,g2,a1,a2,a3,b1,b2,d1]`·그룹 순서 `[03 Gamma,01 Alpha,02 Beta,04 Delta]`. 곡 **제목**(`SPAN.cell-title` `g1`)을 둘째 곡 아래로 드래그 → 큐 `[g2,g1,a1,a2,a3,b1,b2,d1]`, `currentIndex=null` 유지(드래그가 재생 클릭으로 이어지지 않음)
    - **라이브러리 폴더 제목 드래그(폴더만)**: 리스트형에서 `01 Alpha` 제목을 `04 Delta` 아래로 → 큐 `[g2,g1,b1,b2,d1,a1,a2,a3]`·표시 `[03 Gamma,02 Beta,04 Delta,01 Alpha]`, 폴더 펼침(`aria-expanded=true`) 유지. 그리드형에서 `02 Beta` 제목을 `03 Gamma` 위로 → 큐 `[b1,b2,g2,g1,d1,a1,a2,a3]`·타일 `[02 Beta,03 Gamma,04 Delta,01 Alpha]`. 썸네일 리스트형에서 `04 Delta` 제목을 첫 폴더 위로 → 큐 `[d1,b1,b2,g2,g1,a1,a2,a3]`·타일 `[04 Delta,02 Beta,03 Gamma,01 Alpha]`. 라이브러리 곡 행 커서 `pointer`(드래그 아님) 확인
    - **NowPlaying 상단 토글로 숨기기/보이기**: 라이브러리 숨김 → 스테이지 `left 14`·폭 1092·버튼 `라이브러리 보이기`/`off`, 복원 후 재생목록·라이브러리 둘 다 숨긴 최소 화면에서도 NowPlaying 상단 토글 유지·하단 독 없음·스크린샷(`r23-minimal.png`), 둘 다 복원
    - **스킨 모드 오버레이**: Odyssey 활성 시 `.stage-toggles .panel-toggles.overlay`가 스킨 오른쪽 위(`1043,19`–`1101,49`, 스킨 `338,14`–`1105,250`)에 표시되고 하단 독 없음, `재생목록 숨기기` 클릭 → 재생목록 제거·오버레이 유지·스크린샷(`r23-odyssey.png`), Modern 복귀 후 `Ctrl+Q` 종료, 사용자 설정 원상 복구
  - 24차(라이브러리·재생목록 정렬 독립 + 우측 아래 창 크기 조절 그립): 디버그 앱 8곡·4폴더 픽스처 + CDP + 실제 Win32 마우스 입력 + 스크린샷:
    - 초기 `libraryFolderOrder`(state·설정)와 라이브러리/재생목록 표시 순서가 모두 `[01 Alpha,02 Beta,03 Gamma,04 Delta]`로 스냅샷됨 확인
    - 재생목록에서 `03 Gamma` 폴더 제목을 첫 그룹 위로 드래그 → 큐/재생목록 `[03 Gamma,01 Alpha,02 Beta,04 Delta]`로 변경되지만 라이브러리 표시·`libraryFolderOrder`는 `[01 Alpha,02 Beta,03 Gamma,04 Delta]` 그대로. 이어 재생목록에서 `g1` 곡 제목을 `g2` 아래로 드래그 → 큐 `[g2,g1,a1,a2,a3,b1,b2,d1]`, 라이브러리 폴더 순서는 여전히 그대로
    - 라이브러리에서 `04 Delta` 제목을 `02 Beta` 위로 드래그 → 라이브러리 표시·`libraryFolderOrder`만 `[01 Alpha,04 Delta,02 Beta,03 Gamma]`로 변경, 재생목록 큐 `[g2,g1,a1,a2,a3,b1,b2,d1]`·그룹 `[03 Gamma,01 Alpha,02 Beta,04 Delta]`·설정 `trackOrder`(g2,g1)는 그대로, 설정에 `libraryFolderOrder` 독립 저장·스크린샷(`r24-independent.png`) 확인
    - 우측 아래 리사이즈 그립 `.window-resize-grip`: 22×22, `right=1120`/`bottom=720`(창 모서리), 커서 `nwse-resize`, `aria-label=창 크기 조절 (오른쪽 아래)`. 실제 마우스로 창 우측 아래 모서리를 (+70,+40) 드래그 → 창 `1120×720 → 1190×760`(deltaW=70, deltaH=40) 확인. `Ctrl+Q` 정상 종료, 사용자 설정·인덱스·창 상태·실행 폴더 파일 원상 복구
  - 25차(대용량 폴더 추가 — 백그라운드 스캔·진행률·취소): 디버그 앱 + 기존 4곡(2폴더) + 추가할 5000파일 폴더(작은 WAV 5000개, 픽스처 생성 1.9초) + CDP + 스크린샷:
    - 옵션 모달을 연 상태에서 `add_paths` 호출: **IPC 명령이 2.9ms 만에 반환**(백그라운드 워커 시작 후 즉시 반환, UI 프리징 없음)
    - 스캔 중 UI: 옵션 패널 `.opt-scan` 표시(`음악을 불러오는 중… 0%`, `0 / 5000곡`, `스캔 취소` 버튼), 추가 버튼 `불러오는 중… 0%`로 비활성, 기존 큐가 있으므로 상단 중앙 `.scan-banner`도 표시(`불러오는 중… 0%`·취소 버튼)·스크린샷(`r25-scanning.png`). 스캔 중 `set_volume(0.66)` 14ms·`get_state` 7ms로 정상 응답(큐는 아직 4곡, `scanning=true`, `0/5000`)
    - 완료: 추가 반환 후 약 2.0초 뒤 `scanning=false`·큐 **5004곡**·소스 2개·`volume=0.66` 유지, 옵션 진행률/배너 사라짐·추가 버튼 `음악 폴더 추가`로 복귀, 설정 `sources` 2개·`trackOrder` 5004개 저장, stderr `[scan] 음악 폴더 추가 완료: 5000/5000곡 (+5000)`·스크린샷(`r25-done.png`), `Ctrl+Q` 종료·사용자 설정 원상 복구
  - 26차(휠 1% 단위·라이브러리 폴더 접기 토글·옵션 모두 제거·10폴더 드롭 후 최대화/복원 창 이동 수정): 디버그 앱 8곡·4폴더 + 10폴더×1000파일 픽스처 + CDP + 실제 Win32 마우스 입력 + 스크린샷:
    - **휠 1%**: Modern Transport 볼륨 슬라이더에서 `mouseWheel deltaY=-100` → `volume=0.71`·표시 `71`, `+100` → `0.70`·`70`. Odyssey 스킨 볼륨 슬라이더에서도 `0.70→0.71→0.70` 확인
    - **라이브러리 폴더 접기**: 헤더 오른쪽 `.lib-collapse-btn`(초기 `모든 폴더 접기`, 활성, right=307/headRight=315) 클릭 → 곡 행 0·4폴더 `aria-expanded=false`·라벨 `모든 폴더 펼치기`, 다시 클릭 → 8곡 행 복귀·라벨 `모든 폴더 접기`, 그리드 보기에서는 `disabled=true`
    - **옵션 모두 제거**: `.opt-remove-all`(`모두 제거`)이 `.opt-primary`(`음악 폴더 추가`) 왼쪽 같은 줄에 배치. 클릭 시 확인 창(`음악 폴더 모두 제거` / `모든 음악 폴더와 곡을 라이브러리에서 제거할까요?` / `모두 제거`·`취소`), 취소 시 8곡·소스 1개 유지. 다시 클릭→확인 시 큐 0·소스 0·파일 유지·빈 안내 표시, 옵션 닫고 같은 폴더를 `add_paths`로 다시 추가하면 8곡 복원
    - **10폴더 드롭 + 최대화/복원 + 창 이동**: 10개 폴더×1000파일을 한 번에 `add_paths`로 추가(스캔 중 `.scan-banner` 표시, `data-tauri-drag-region="true"`). 스캔 중 실제 마우스 더블클릭(NowPlaying 드래그 영역) → 최대화(`IsZoomed=true`), 다시 더블클릭 → 복원(`IsZoomed=false`, 배너 유지). 이어 **스캔 배너 자체를 실제 마우스로 드래그** → 창 `(44,24)` 이동, NowPlaying 상단 드래그 영역 드래그 → `(32,18)` 이동 확인(이전에는 배너가 상단 중앙 드래그 영역을 가려 창 이동이 막혔음). `Ctrl+Q` 종료, 사용자 설정·인덱스·창 상태 원상 복구
  - 27차(10개 폴더 추가 후 보기 방식 와리가리 시 리스트/섬네일 리스트 빈 공간 수정): 디버그 앱 4곡(1폴더) → 10개 폴더×25파일(250곡) 백그라운드 추가(총 254곡, 가상 스크롤 임계 80 초과) 후 CDP로 스크롤·보기 전환 반복:
    - 리스트형에서 1200px 스크롤 → 섬네일 그리드로 전환 → 리스트형 복귀: 새 `.pl-table`의 `scrollTop=0`, 행 13개 렌더·화면 내 보이는 행 5개·첫 행 오프셋 70px·상단 스페이서 0 (빈 상단 공간 없음)
    - 섬네일 리스트형에서 1200px 스크롤 → 메이슨리 전환 → 섬네일 리스트형 복귀: 새 `.thumb-list`의 `scrollTop=0`, 첫 앨범 오프셋 8px·첫 앨범 제목 `00 Small`·곡 행 12개(첫 행 오프셋 43px)로 맨 위부터 정상 표시·스크린샷(`r27-thumb-top.png`)
    - 리스트형(스크롤 900) ↔ 섬네일 리스트형(스크롤 900) 왕복 2회 반복: 매번 `scrollTop=0`·상단 앨범/행 표시 확인, `Ctrl+Q` 정상 종료·사용자 설정 원상 복구
  - 28차(인윈도우 레이아웃 매니저 — Dockview 없이 자체 트리·스플리터·프리셋·숨김/복원·저장): 디버그 앱 5곡·2폴더 + CDP + 스크린샷:
    - 기본 트리: 루트 row `[310,"fill"]` + 내부 column `["auto","fill"]`, 라이브러리 `(14,14 310×692)`·플레이어 `(338,14 768×296)`·재생목록 `(338,324 768×382)`, 간격 14px, 기존 `.lib-resizer` 제거·새 `.dock-resizer` 2개(`라이브러리 창 너비 조절`/`플레이어·재생목록 높이 조절`). Now Playing 상단 `.layout-btn` 클릭 → 네이티브 popover `.layout-menu` `(776,48 268×315)`에 프리셋 3개·현재 `기본`·`기본값으로 초기화`·힌트 표시, 재클릭으로 닫힘
    - 라이브러리 스플리터 실제 드래그(+70) → 폭 380·플레이어 left 408·`preset:"custom"`·설정 `layout.version=1`/`root.sizes[0]=380`/`libraryWidth=380` 저장. 플레이어/재생목록 가로 스플리터(+60) → 296→356·재생목록 382→322·내부 sizes `[356,"fill"]`, 더블클릭 → `"auto"`(296), 라이브러리 스플리터 더블클릭 → 310
    - 프리셋: `player-top`(플레이어 1092×296 전체 폭 상단, 아래 라이브러리 310 + 재생목록 768), `library-right`(라이브러리 x=796~1106, 플레이어·재생목록 왼쪽 768), `default` 복원 및 각 `settings.json` `layout.preset` 저장 확인
    - 숨김/복원: 라이브러리 숨김 → leaf hidden·`libraryHidden` true·플레이어/재생목록 1092 전체 폭, 복원. 재생목록 숨김 → 플레이어 슬롯 높이 692, `player-top` 전환 후에도 재생목록 숨김 유지, 다시 표시 → 아래 행 복원. `기본값으로 초기화` → 기본 310/auto/전체 표시
    - EQ: 플레이어 leaf 안에서 열려 플레이어 281→449(+168), EQ `(339,185 766×168)`가 카드 안에 완전히 표시·재생목록 229로 축소, `player-top`에서도 EQ가 상단 플레이어 행 안에 유지, 닫으면 281 복귀. Odyssey 스킨 오버레이 `.layout-btn` → `.layout-menu` 크림 `rgb(241,236,224)` 테마·프리셋 전환(스킨 viewport 1091×236, 슬롯 1092×238). Modern 기본 복귀, `Ctrl+Q` 종료·사용자 설정 원상 복구 (실패 0)
  - 29차(Now Playing+Transport 단일 플레이어 카드 병합·재생목록 제목 M3U 메뉴 이동·레이아웃 재시작/마이그레이션): 디버그 앱 5곡·2폴더 + CDP + 네이티브 다이얼로그 창 감지 + 3회 실행(설정 백업/복구):
    - **플레이어 카드 병합**: `.player-card` `(338,14 768×281)` 1px 테두리/14px 라운드/단일 그라데이션, Now Playing `(339,15 766×170)`·Transport `(339,185 766×109)`가 간격 없이 맞닿고 자체 테두리 0px·투명 배경·Transport 상단 1px 구분선. 플레이어 스플리터 +70 → 카드가 슬롯 351 높이를 채우고 Now Playing 170→240·Transport 하단 364/카드 하단 365 고정·재생목록 top 379; 더블클릭 → auto 281. EQ 열면 카드 안 중간 섹션(Now Playing 170 / EQ 168 / Transport 109, 카드 449)으로 표시되고 왼쪽 테두리 0px·재생목록 477부터
    - **재생목록 제목 메뉴**: `.playlist-head .text-btn` 0개, `.pl-title`이 `≡ 재생목록 5 ▾` 버튼(`aria-haspopup="menu"`). 클릭 → `.pl-menu` `(348,358 244×137)` role=menu에 `M3U 저장`·`M3U 열기` 항목(설명·아이콘), 제목 버튼 재클릭/바깥 클릭으로 닫힘. 각 항목 클릭 시 실제 네이티브 다이얼로그(`M3U로 재생목록 저장` HWND 2885400 / `M3U 파일 불러오기` HWND 984612)가 열리고 WM_CLOSE로 닫음 — 메뉴 닫힘·큐 5곡 유지. Odyssey 크롬에서 메뉴 배경 `rgb(245,240,229)`·텍스트 `rgb(43,37,35)`
    - **재시작 복원**: `player-top` 전환 후 라이브러리 310→360(+50), 플레이어 281→321(+40) 드래그 → 설정 `layout.preset:"custom"`, root sizes `[321,"fill"]`, 내부 `[360,"fill"]`·`libraryWidth:360`·`cardH=321` 저장. `Ctrl+Q` 종료 후 재실행 → 같은 sizes·`player-top` 구조·플레이어 321·라이브러리 360·재생목록 위치·메뉴 `사용자 지정` 복원
    - **레거시 마이그레이션**: `layout` 없는 설정(`libraryWidth:420, libraryHidden:true, playlistHidden:true`)으로 실행 → `state.layout` version 1 기본 트리 `[420,"fill"]`·hidden leaf 2개·레거시 필드 동기화·설정 파일에 `layout` 기록. 라이브러리/재생목록 DOM 제거, 플레이어 슬롯 1092×692·카드 692(Now Playing 581·Transport 109) 전체 채움. 메뉴 현재 `기본` 확인 후 초기화 → 310px·전체 패널·`libraryHidden`/`playlistHidden` false·기본 배치 복원. 3회 모두 `Ctrl+Q` 정상 종료·사용자 설정 원상 복구 (실패 0)
  - 30차(레이아웃 프리셋 추가 — `플레이어 상단 · 라이브러리 우측`): 디버그 앱 5곡·2폴더 + CDP + 스크린샷 + 재시작(설정 백업/복구):
    - 메뉴에 프리셋 4개(`기본`, `플레이어 상단`, `플레이어 상단 · 라이브러리 우측`, `라이브러리 오른쪽`)가 표시되고(팝오버 `268×382`, 화면 안), 새 프리셋 설명은 `플레이어 전체 너비 · 아래 [재생목록][라이브러리 우측]`, 기존 `플레이어 상단` 설명은 `아래 [라이브러리][재생목록]`으로 갱신
    - 새 프리셋 선택: state `preset:"player-top-library-right"`, root column → player 전체 폭 `(14,14 1092×281)`, 아래 행 top 309에 playlist `(14,309 768×397)` 왼쪽·library `(796,309 310×397)` 오른쪽(간격 14, 오른쪽 끝 1106), `settings.json` `layout.preset`·root children `[playlist, library]`·sizes `["fill",310.0]`·`libraryWidth:310` 저장
    - 경계 리사이저(재생목록 슬롯 안) 실제 드래그 −40 → 라이브러리 350·재생목록 728(라이브러리 오른쪽 끝 1106 유지), `preset:"custom"`·root sizes `["fill",350.0]`·`libraryWidth:350` 저장. 더블클릭 → 라이브러리 310 복원, 새 프리셋 재선택 → 저장. `Ctrl+Q` 후 재실행 → 프리셋 id `player-top-library-right` 유지(Rust 로드 시 `custom` 폴백 없음)·같은 배치 복원·메뉴 활성 항목과 현재 라벨 `플레이어 상단 · 라이브러리 우측` 확인, `Ctrl+Q` 종료·사용자 설정 원상 복구 (실패 0)
  - 31차(레이아웃 프리셋 추가 — 플레이어 하단 2종 + 스플리터 포인터 가드): 디버그 앱 5곡·2폴더 + CDP + 스크린샷 + 재시작(설정 백업/복구):
    - 메뉴가 6개 프리셋(`기본`, `플레이어 상단`, `플레이어 상단 · 라이브러리 우측`, `플레이어 하단`, `플레이어 하단 · 라이브러리 우측`, `라이브러리 오른쪽`)으로 늘어남 — 팝오버 `(776,48 268×517)` 화면 안, 새 설명 `아래 플레이어 전체 너비 · 위 [라이브러리][재생목록]`/`위 [재생목록][라이브러리 우측]` 확인
    - `플레이어 하단`: state root column `["fill","auto"]`·children `[row, player]`, 플레이어 카드 `(14,425 1092×281)`이 화면 하단(`bottom=706`) 전체 폭, 위 행 top 14~411에 라이브러리 `(14,14 310×397)`·재생목록 `(338,14 768×397)`, 설정 `preset:"player-bottom"`·root sizes `["fill","auto"]`. 경계 드래그 −40(위로) → 플레이어 281→321(Now Playing 170→210, Transport 109 하단 고정)·위 행 397→357, `preset:"custom"`·root `["fill",321.0]` 저장; 더블클릭 → `auto` 281 복원
    - `플레이어 하단 · 라이브러리 우측`: 하단 플레이어 `(14,425 1092×281)`, 위 행 top 14~411에 재생목록 `(14,14 768×397)` 왼쪽·라이브러리 `(796,14 310×397)` 오른쪽, root sizes `["fill","auto"]`·내부 `["fill",310.0]` 저장. 위 행 경계 드래그 −40 → 라이브러리 350·재생목록 728·플레이어 top 425 유지, `preset:"custom"`·내부 `["fill",350.0]` 저장, 더블클릭 → 310 복원
    - 스플리터 드래그 중 버튼이 떨어진 다른 포인터/호버 `pointermove`(`buttons=0`)가 크기를 404px로 튀게 하던 문제를 `pointerId` 일치 + `buttons & 1` 검사로 수정(수정 전 재현 404, 수정 후 정확히 321). `Ctrl+Q` 후 재실행 → `preset:"player-bottom-library-right"` id 유지·하단 플레이어/위 행 배치 복원·6개 메뉴 활성 항목과 현재 라벨 `플레이어 하단 · 라이브러리 우측` 확인, `Ctrl+Q` 종료·사용자 설정 원상 복구 (실패 0)
  - 32차(주변 UI 자동 유도 색 적용 + 스킨 메이커 색 팔레트): 디버그 앱 5곡·2폴더 + 사용자 스킨 2개(`e2e-auto-skin` 짙은 파랑, `e2e-auto-light` 크림) + CDP + 스크린샷 + 재시작(설정·스킨 폴더 백업/복구):
    - Modern(기본): `data-chrome="default"`, `--c-*` 인라인 변수 없음, 재생목록 배경 `rgb(18,24,32)`·제목 글자 `rgb(233,238,245)` 그대로
    - **자동 유도(어두운 스킨)**: `theme.colors`만 가진 새 사용자 스킨 저장·`set_skin` → `data-chrome="custom"`, 인라인 변수 `panel=#0f1b2d`·`panelAlt=#1d293a`(유도)·`text=#e6f0ff`·`muted=#8fa7c4`·`border=#253042`·`control=#212c3d`·`onControl=#e6f0ff`·`accent=#3fa9ff`·`accentAlt=#ff5c8a`. 재생목록/레이아웃 메뉴/옵션 카드 배경 = `color-mix(panel 45%, panelAlt)` 계산값 `rgb(23,35,52)`, 제목 글자 `rgb(230,240,255)`, 보조 글자/카운트 배지 = `control`/`text`, 강조 = `rgb(63,169,255)` 확인·스크린샷(`r32-auto-dark-blue.png`)
    - **자동 유도(밝은 크림 스킨)**: `paper/paper-light/ink/...` 토큰 스킨 적용 → 인라인 변수 `panel=#f2e7c9`·`panelAlt=#faf3df`·`text=#2a2118`·`muted=#7a6a55`·`border=#3b2f23`·`control=#2d2420`·`onControl=#fff7e8`·`accent=#c2571a`·`accentAlt=#b02a37`, 재생목록/옵션 카드 배경 `rgb(246,238,213)`, 제목 글자 `rgb(42,33,24)`, 기본 화면 설정 글자색도 팔레트 잉크/곡 목록색으로 자동 매핑되어 가독성 확인·스크린샷(`r32-auto-light-cream.png`)
    - **Odyssey 내장 프리셋**: `data-chrome="odyssey"`, Odyssey 9색 인라인 변수, 재생목록/레이아웃 메뉴 배경 `rgb(242,236,225)`(일반화된 `color-mix` CSS에서 계산된 크림 값) 확인·스크린샷(`r32-odyssey-generalized.png`)
    - **스킨 메이커 팔레트**: `e2e-auto-skin` 편집 열기 → `앱 크롬 테마` 옵션 4개(`auto/default/odyssey/custom`), 자동 모드에서 9색 팔레트가 자동 유도값(`#0f1b2d`, `#1d293a`, `#e6f0ff`, `#8fa7c4`, `#253042`, `#212c3d`, `#e6f0ff`, `#3fa9ff`, `#ff5c8a`)으로 표시. 패널 색만 `#203040`으로 변경 → 모드 `custom`, 나머지 유도값 유지. `저장 후 적용` → 스킨 JSON `chromePalette`(panel `#203040` 등) 저장·`chrome` 없음, 앱 즉시 `--c-panel=#203040`·재생목록 배경 `rgb(30,44,61)`로 변경·스크린샷(`r32-custom-applied.png`). 다시 편집 → `자동 유도로 초기화` → `저장 후 적용` → `chromePalette` 제거·`--c-panel=#0f1b2d`·재생목록 배경 `rgb(23,35,52)` 복귀·스크린샷(`r32-auto-reset-applied.png`)
    - **재시작**: `Ctrl+Q` 후 재실행 → `activeSkin=e2e-auto-skin`, `data-chrome="custom"`, 자동 유도 팔레트(panel `#0f1b2d`·accent `#3fa9ff`·accentAlt `#ff5c8a`)와 재생목록 배경 `rgb(23,35,52)` 유지. `Ctrl+Q` 정상 종료, 사용자 설정·스킨 폴더 원상 복구 (실패 0)
  - 33차(스킨 메이커 별도 창 + 실시간 미리보기 + 다른 이름 저장 + 스킨 삭제): 디버그 앱 5곡·2폴더 + 사용자 스킨(`e2e-editor-skin`) + CDP 2페이지 + 스크린샷 + 재시작(설정·`<exe>/skins` 백업/복구):
    - **별도 창**: 메인에서 `편집` 클릭 → `skin-editor` 창이 두 번째 CDP 페이지로 열리고(페이지 2개), 메인 창은 활성 스킨(`e2e-editor-skin`)과 초안 팔레트를 그대로 표시. 편집기 창 제목·id·`앱 크롬 테마` 자동 모드·9색 팔레트 행·버튼 라벨 `저장 후 종료` 확인
    - **실시간 미리보기**: 저장 전 편집기에서 패널 `#203040`·강조 `#ff3366`으로 변경 → 메인 창 주변 UI `--c-panel=#203040`, `--c-accent=#ff3366`, 재생목록 배경 `color-mix` 값이 즉시 바뀌고 저장된 스킨 번들의 팔레트는 그대로(미저장) 확인
    - **닫기 취소**: 저장하지 않고 편집기 창을 닫으면 메인 창이 원래 저장된 팔레트(패널 `#0f1b2d`·강조 `#3fa9ff`·재생목록 `rgb(23,35,52)`)로 복귀하고 활성 스킨 id 유지
    - **다른 이름으로 저장**: 기존 `E2E Editor Skin`을 `저장 후 종료` → `E2E Editor Skin Copy`(`e2e-editor-skin-copy`)가 새로 저장·활성화되고 원본 스킨 파일/팔레트는 그대로 유지, 메인 창에 저장된 팔레트(`#203040`/`#3fa9ff`) 적용·편집기 창 닫힘
    - **반복 저장**: 복사본을 다시 편집해 `저장 후 종료` → `E2E Editor Skin Copy 2`(`e2e-editor-skin-copy-2`)가 추가되고 이전 복사본은 유지(스킨 목록 `e2e-editor-skin`, `e2e-editor-skin-copy`, `e2e-editor-skin-copy-2`)
    - **스킨 삭제**: 옵션 → 스킨의 `삭제` 버튼이 내장 스킨에서 비활성, 사용자 스킨에서 활성. 클릭 시 확인 창(`스킨 삭제`) → 취소 시 유지 → 확인 시 `<exe>/skins/e2e-editor-skin-copy-2` 폴더가 Windows 휴지통으로 이동하고 목록에서 제거, 활성 스킨이었으므로 Modern(`default`)으로 폴백(`data-chrome="default"`, 스킨 뷰포트 없음)·설정 저장 확인
    - `Ctrl+Q` 정상 종료, 사용자 설정·스킨 폴더 원상 복구 (실패 0)
  - 34차(Odyssey 창 정리 버튼을 스킨 네이티브 요소로 편집): 임시 exe/설정 + 내장 `odyssey` + CDP:
    - 메인 창에서 앱 오버레이(`.stage-toggles`) 없이 스킨 내부 `stage-controls`의 `btn-library`·`btn-playlist`·`btn-layout`만 렌더됨(총 스킨 버튼 10개) 확인
    - `btn-library` 클릭 → `libraryHidden=true`, 다시 클릭 → `false`; `btn-playlist` 클릭 → `playlistHidden=true`, 다시 클릭 → `false`
    - `btn-layout` 클릭 → 전역 `.layout-menu` 팝오버 열림(프리셋 6개), `default` 프리셋 클릭 시 메뉴 닫힘 확인
    - 스킨 메이커 창에서 레이어 목록에 `btn-library`·`btn-playlist`·`btn-layout` 표시, `btn-library` 선택 시 인스펙터 동작이 `ui.toggleLibrary`로 표시됨(총 레이어 46개) 확인
  - 35차(Classic 스킨을 Modern 기본 플레이어와 동일하게 재작성): 임시 exe/설정(`skin: classic-demo`) + 1곡 픽스처 + CDP + 스크린샷:
    - 스킨 뷰포트 `(338,14 768×281)`이 Modern `.player-card`와 동일, 앱 오버레이 없음, 스킨 버튼 14개(transport 4 + `btn-shuffle`·`btn-repeat`·`btn-eq`·`btn-rg`·`btn-mute` + `btn-library`·`btn-playlist`·`btn-layout`·`btn-minimize`·`btn-close`) 확인
    - 트랙 클릭 재생 → 상태 `재생 중`, 제목 `01. Sample Track`, 아티스트 `알 수 없는 아티스트`, 파일 `Demo Album/01. Sample Track.wav`, 시간 `0:00`/`0:01`, 볼륨 값 `70` 표시·스크린샷으로 Modern 카드 외형(그라데이션·글로우·커버·스펙트럼·컨트롤 배치) 확인
    - `btn-library` 클릭 → `libraryHidden=true`, 다시 클릭 → `false`; `btn-layout` 클릭 → 전역 `.layout-menu`(프리셋 6개) 열림·`default` 선택 시 닫힘
    - 스킨 메이커 레이어 목록 31개, `btn-library` 선택 시 인스펙터 동작 `ui.toggleLibrary`·바인딩 `player.libraryHidden` 표시 확인
  - 36차(M3U 저장·열기 경로 기억 + 재생목록 메뉴 M3U 파일 목록): 디버그 앱 포터블 픽스처 3곡·2폴더 + CDP + 2회 실행(창 상태 백업/복구, 사용자 `settings.json` SHA-256 유지 확인):
    - 최초 `m3uPaths=[]`·큐 `b1.wav` 1곡·라이브러리 3곡, 제목 메뉴에 `M3U 저장`·`M3U 열기`만 표시(목록·구분선 없음). `export_m3u`(save-a→save-b)·`import_m3u`(open) 후 `m3uPaths=["open.m3u","save-b.m3u","save-a.m3u"]`(최근 순, `\\?\` 없음) 저장
    - 목록의 `open.m3u` 클릭 → 메뉴 닫힘·큐 `["b1.wav","a1.wav"]` 복원·재생 시작 없음(정지 유지), `M3U 파일` 목록은 파일명+폴더 순으로 표시(각 항목 `role=menuitem`, `aria-label="… M3U 파일 열기"`)
    - 실행 중 `save-b.m3u` 삭제 후 메뉴 열기 → `sync_m3u_paths`가 목록·상태·설정에서 제거(`open.m3u`,`save-a.m3u`만 남음). `late.m3u` 열기 → `["late.m3u","open.m3u","save-a.m3u"]` 등록·큐 `["b1.wav","a1.wav","a2.wav"]` 유지(폴더 재스캔으로 사라지지 않음), 빈/없는 M3U 실패는 미등록
    - 재시작(포트 9334): `portable=true`, 시작 시 사라진 `save-a.m3u` 자동 정리로 `["late.m3u","open.m3u"]` 복원, 메뉴 `M3U 파일` 목록 2개·큐/라이브러리 유지, 제목 메뉴 팝오버가 뷰포트 안에 표시. 3개 페이즈 모든 체크 통과·실패 0
  - 37차(커버 썸네일·LRU·지연 로드 메모리 절감 A/B): 디버그 앱 포터블 픽스처 48앨범(각 1600×1600·2.2MB `cover.jpg` + WAV, 총 ~107MB) + CDP + 구/신 exe 비교(창 상태 백업/복구, 사용자 `settings.json` SHA-256 유지 확인):
    - 구 exe(원본 커버): 기준선(빈 라이브러리) 389.3MB WS/249.9MB private → 48앨범 그리드 스크롤 후 586.0MB/439.8MB, 커버 증가분 **+196.7MB WS/+189.9MB private**(렌더러 +67MB, 브라우저 +108MB, `.lib-tile img` 48개)
    - 신 exe(`read_cover_thumb` 512px JPEG·동시 2개 제한·`CoverImage` IntersectionObserver 지연 로드·LRU 24개/8MB): 기준선 386.2MB/251.4MB → 464.1MB/323.4MB, 커버 증가분 **+77.9MB WS/+72.0MB private**(-60%, 화면 밖 타일 `img` 해제·상단 복귀 후 10개만 유지). 두 실행 모두 `portable=true`·48곡 스캔·설치 설정 무변경
    - `read_cover_thumb` 단일 1600×1600 2.2MB JPEG 호출(디버그 exe): 230ms, 결과 159KB(원본 대비 ~14배), 1600×800 PNG 512px 썸네일 치수·JPEG 매직 단위 테스트 통과
  - 38차(스킨 메이커 선택 텍스트 요소별 글자 크기·직접 색 지정): 디버그 앱 포터블 픽스처(Odyssey 복사 사용자 스킨 `e2e-text-skin`) + CDP 2창(메인 + 스킨 메이커, 포트 9360, 창 상태 백업/복구, 실제 `settings.json` SHA-256 유지 확인):
    - 메인 `activeSkin=e2e-text-skin` 확인 → `open_skin_editor_window`로 스킨 메이커 창 연결(레이어 46개). 레이어 목록에서 `time-total` 선택 → 인스펙터 `선택한 요소` ID `time-total`, `글자 크기(px)` number 입력(placeholder `9`=폰트 토큰 크기), `색상 토큰` select(`ink`), `색상 직접 지정` color 입력 표시
    - `글자 크기(px)` 28 + color picker `#00cc66` 입력 → `색상 토큰`이 `직접 지정 (#00cc66)`(`__direct`)로 전환, 캔버스 미리보기 `.sk-text`(0:00)가 `font-size:28px`·computed `rgb(0, 204, 102)`로 즉시 렌더
    - `저장 후 종료` → 기존 스킨을 덮어쓰지 않고 복사본 `e2e-text-skin-copy`가 저장됨(`time-total.style={fontSize:28,color:"#00cc66"}`), `activeSkin`이 복사본으로 전환. 7개 체크 모두 통과·실패 0
  - 39차(숫자 조절 툴팁 + 재생목록 섬네일 리스트 접기 + 사이드바 폴더 수 + 50앨범 커버 캐시 재사용): 디버그 앱 포터블 픽스처 50앨범(각 800×800·561KB `cover.jpg` + WAV, `watchFolders: false`) + CDP(포트 9361, 창 상태 백업/복구, 실제 `settings.json` SHA-256 유지 확인):
    - 사이드바 헤더: 자식 순서 `section-label → folder-count → lib-views → count → lib-collapse-btn`, 왼쪽 `50폴더`(x=88.6)가 보기 토글(x=126.7)보다 왼쪽·오른쪽 `50곡` 표시
    - 커버: 그리드로 50앨범을 끝까지 스크롤한 뒤 **실행 중 50개 `cover.jpg`를 모두 `.bak`으로 이름 변경**하고 맨 위→맨 아래→맨 위로 스크롤해도 매번 보이는 타일 이미지(12/10/12/10개)가 표시되고 복귀 41ms·32ms(디스크 재읽기 없음). LRU를 256개/32MB로 늘려 50앨범을 모두 캐시하고 화면 밖 타일만 디코드 해제
    - 툴팁(20px·굵기 800·뷰포트 안): Modern 볼륨 스킨 슬라이더 드래그 60% → `60`(위), 휠 1노치 → `59`(위), EQ 첫 밴드 3.5 → `+3.5 dB`(오른쪽 세로 배치), 옵션 화면 설정 썸네일 120% → `120%`(위), Odyssey 전환 후 볼륨 슬라이더 드래그 → `60`(아래)·휠 → `59`(아래). 모두 릴리스/지연 뒤 사라짐
    - 재생목록 섬네일 리스트형(50앨범): 첫 앨범 헤더 클릭 → `aria-expanded=false`·행 0개·높이 94→40px·다음 앨범 top 437→383px, 재클릭 → 1행·94px 복원. 모든 폴더 접기 버튼 활성(`disabled` 없음, 제목 `리스트형·섬네일 리스트형`) → 50앨범 모두 접힘(총 행 0) → 재클릭 → 50행 펼침. 10개 체크 모두 통과·실패 0
  - 40차(라이브러리 하단 검색 + 기본 스킨 우측 상단 옵션 버튼 + 스킨 메이커 객체): 디버그 앱 포터블 픽스처 3앨범·4곡(WAV, `watchFolders: false`) + CDP(포트 9364, 창 상태 백업/복구, 실제 `settings.json` SHA-256 유지 확인):
    - 하단 풋터 자식 `library-search → options-open`(검색 x=25, 옵션 x=253, 간격 6px), `placeholder`/`aria-label` `라이브러리 검색`, 그리드 보기에서 `album 02` 입력 → 1타일(`Album 02`)·`1폴더`·`2/4곡`·지우기 버튼 표시·모든 폴더 접기 비활성. `zzzz` → 타일 0·`0폴더`·`0/4곡`·`검색 결과가 없습니다`, Esc → 검색어 지우고 포커스 해제·3타일·`4곡` 복원, `Album 03` → 1타일 후 ✕ 클릭 → 3타일·`3폴더`·`4곡` 복원
    - 기본 Modern 우측 상단 `stage-controls`에 `btn-options`(`aria-label="옵션"`·아이콘·레이아웃과 최소화 사이) 표시, 클릭 시 옵션 모달 열림·닫기 확인
    - 스킨 메이커(Modern 템플릿, 레이어 34개·미리보기 `.sk-button` 15개): `btn-options` 선택 시 인스펙터 ID `btn-options`·리소스 `topbar-options`·동작 `ui.openOptions`(동작 셀렉트에 `ui.openOptions` 포함)·리소스 목록 22개에 `topbar-options` 표시. 5개 체크 모두 통과·실패 0

- **옵션 패널 · 보기 방식 · 음악 폴더 관리**:
  - 사이드바 하단의 플러그인·자동 시작·폴더 감시·스킨·업데이트를 모두 **옵션** 모달(`OptionsPanel.svelte`)로 이동(풋터에는 옵션 버튼만, `Space` 힌트 텍스트 제거). 옵션에서 플러그인 관리자·스킨 메이커·업데이트 모달을 열면 옵션은 자동으로 닫힘
  - 옵션의 `음악 폴더 추가`는 네이티브 폴더 선택 다이얼로그(다중 선택)로 `add_paths`를 호출해 하위 폴더의 모든 오디오 파일을 폴더별로 자동 인식(스캔은 백그라운드 스레드에서 진행되고 진행률·취소 UI 표시). 추가 버튼 왼쪽의 **`모두 제거`**(`.opt-remove-all`)는 등록된 모든 음악 폴더와 곡을 라이브러리에서 제거(파일은 유지, `remove_all_sources`, `excludedTracks`에 기록되어 폴더 재추가 시 복원, `삭제 시 확인` 설정에 따라 확인 창 표시). 소스 목록의 ✕는 `remove_source`로 소스와 곡을 제거하고 설정에 저장
  - 왼쪽 라이브러리: **리스트형 / 섬네일 – 사각 그리드 / 섬네일 트랙(가로 썸네일 카드 아래 접기 가능한 곡 목록)** 3개 아이콘 토글. 그리드 타일 클릭 시 폴더 첫 곡 재생, 섬네일 트랙 카드 클릭 시 재생 없이 트랙 목록 접기/펼치기, 현재 폴더 강조, 실제 폴더 커버(없으면 CoverImage 폴백) 표시
  - 오른쪽 재생목록: 헤더의 4개 아이콘 토글 — **리스트형**(폴더별 그룹 헤더 + 접기/펼치기, 고정 높이 가상 스크롤) / **섬네일 그리드**(폴더 카드) / **섬네일 리스트형**(앨범당 사진 한 장 위에 헤더+전체 곡 행, 가상화) / **메이슨리 그리드**(폴더 카드에 전체 곡 목록, 가장 짧은 열 우선 배치)
  - 옵션의 `종료 시 트레이`(기본 켜짐)와 `화면 설정`(라이브러리·재생목록 각각 썸네일 60~160%, 앨범 제목·노래 목록 크기/색, 슬라이더 더블클릭으로 해당 값 기본값 초기화, 전체 `기본값` 초기화)이 `closeToTray`·`appearance` 설정으로 저장되어 재시작 후에도 유지
  - 곡 우클릭 `색 변경`(프리셋 8색+직접 선택)으로 바꾼 곡 배경색이 `trackColors`에 저장·재시작 복원, Windows 상단 타이틀 바를 제거하고 브랜드 헤더의 커스텀 최소화/닫기 버튼·드래그 영역으로 대체
  - 옵션 `삭제 시 확인`(기본 켜짐)으로 삭제 전 확인 메시지를 띄우고, `삭제 시 휴지통으로 이동`(기본 꺼짐)이 꺼져 있으면 재생목록에서만 삭제·켜져 있으면 실제 파일을 Windows 휴지통으로 이동. 곡 우클릭 팝업의 `삭제` 버튼으로 모든 보기·사이드바에서 삭제 가능하며 Now Playing 상단 바로 창 이동/최대화·최소화/닫기 가능
  - 검색창의 북마크 왼쪽 팔레트 아이콘으로 우클릭 색 지정한 곡만 보기(검색과 AND)
  - `설정 저장` 섹션의 `실행 파일과 같은 폴더에 저장`으로 `settings.json`·`library-index.sqlite3`를 실행 파일 옆에 두거나 앱 데이터 폴더로 되돌림
  - 사이드바 상단의 중복 `음악 폴더 추가` 버튼은 제거(폴더 추가는 옵션 모달 또는 창 드래그&드롭), 왼쪽 라이브러리 창은 오른쪽 경계 드래그로 220~560px 조절·더블클릭으로 310px 초기화
- **SMTC 커버 경로 정규화**: WinRT `StorageFile.GetFileFromPathAsync`가 `\\?\` verbatim 경로를 거부(UNABLE_TO_MASK_PATH)하는 문제를 수정 — 커버 파일 경로에서 `\\?\`/`\\?\UNC\` 접두사를 제거해 폴더 커버가 OS 미디어 오버레이에 실제로 표시되도록 함(`normalize_winrt_path`)

> Windows PowerShell에서 `npm` 실행 정책 오류가 나면 `npm.cmd`를 사용하세요.

## IPC 계약

| 방향 | 이름 | 내용 |
|---|---|---|
| UI → Rust | `invoke("add_paths")` | 폴더/오디오 파일 경로 배열을 백그라운드 추가 스캔으로 시작(즉시 반환, 진행률은 `player:state`의 `scanning`/`scanProgress`) |
| UI → Rust | `invoke("read_cover")` | 이미지 경로 → 원본 이미지 ArrayBuffer (스킨 리소스 가져오기 등) |
| UI → Rust | `invoke("read_cover_thumb", { path, maxSide? })` | 이미지 경로 → 512px 이하 JPEG 썸네일 ArrayBuffer (작은 이미지·디코드 불가는 원본) |
| UI → Rust | `invoke("play_index" / "toggle_pause" / "next_track" / "prev_track" / "stop" / "seek(positionMs)" / "set_volume(volume)")` | 재생 제어 |
| UI → Rust | `invoke("set_repeat_mode" / "set_shuffle" / "set_eq_enabled" / "set_eq_gains" / "set_playlist_view" / "set_spectrum_active" / "clear_error")` | 모드·EQ·뷰·시각화·오류 |
| UI → Rust | `invoke("move_track(from, to)")` | 재생목록 순서 변경 |
| UI → Rust | `invoke("delete_track(index, toTrash)")` | `toTrash=true`면 곡 파일을 Windows 휴지통으로 이동 후 제거, `false`(기본)면 재생목록에서만 제거(파일 유지) |
| UI → Rust | `invoke("delete_folder(folderKey, toTrash)")` | 폴더 그룹의 곡들을 같은 모드로 제거 → 제거한 곡 수 |
| UI → Rust | `invoke("set_library_view(view)")` | 왼쪽 라이브러리 보기(`list` / `grid` / `thumbnailTracks`) |
| UI → Rust | `invoke("set_layout(layout)")` | 인윈도우 레이아웃 트리(`version`/`preset`/`root`, leaf hidden·px/auto/fill 크기) 검증·클램프 후 저장 — 레거시 `libraryWidth`/`libraryHidden`/`playlistHidden` 동기화 |
| UI → Rust | `invoke("set_library_width(width)")` | 라이브러리 창 너비(220~560px로 클램프·저장, 설정 `libraryWidth` 및 `layout`의 라이브러리 px 동기화) |
| UI → Rust | `invoke("set_appearance(scope, settings)")` | `scope`=`library`/`playlist`, `settings`=`AppearanceSettings`(범위 클램프·색 정규화 후 `appearance` 저장) |
| UI → Rust | `invoke("set_close_to_tray(enabled)")` | 종료 시 트레이(기본 켜짐) 저장 + 트레이 아이콘 생성/제거(끄면 창 닫기 시 완전 종료) |
| UI → Rust | `invoke("set_track_color(trackId, color)")` | 곡 배경색 설정(`#rrggbb`, 소문자 정규화) 또는 해제(`null`) → `trackColors` 저장 |
| UI → Rust | `invoke("set_confirm_delete(enabled)")` | 삭제 시 확인 메시지 토글(기본 켜짐) → `confirmDelete` 저장 |
| UI → Rust | `invoke("set_delete_to_trash(enabled)")` | 삭제 시 휴지통으로 이동 토글(기본 꺼짐) → `deleteToTrash` 저장 |
| UI → Rust | `invoke("set_portable_storage(enabled)")` | 설정·라이브러리 인덱스를 실행 파일 폴더 ↔ 앱 데이터 폴더로 복사·전환(`portable`, `storageDir` 반영) |
| UI → Rust | `data-tauri-drag-region` / `getCurrentWindow().{minimize,close,isMaximized,toggleMaximize,startDragging,destroy}()` | 테두리 없는 창 드래그·더블클릭 최대화/복원(커스텀 캡처 핸들러)과 최소화·닫기 버튼, 스킨 메이커 창 닫기(저장 후 `destroy` 포함; capabilities는 `main`·`skin-editor` 창에 적용) — capabilities `core:window:allow-start-dragging`/`allow-is-maximized`/`allow-minimize`/`allow-close`/`allow-destroy`/`allow-toggle-maximize` |
| UI → Rust | `invoke("remove_source(path)")` | 지정한 음악 폴더/파일 소스와 그 안의 곡 제거(설정 저장) → 제거 여부 `bool` |
| UI → Rust | `invoke("sort_queue(key, descending)")` | 대기열 정렬(제목/아티스트/앨범/시간/파일명/폴더) — 현재 곡 유지, 순서 저장 |
| UI → Rust | `invoke("search_tracks(query)")` | 고급 검색식(필드·문구·제외) → 일치하는 대기열 인덱스 배열 |
| UI → Rust | `invoke("save_smart_playlist(name, query)")` | 스마트 재생목록 저장/덮어쓰기(검증 후) → 전체 목록 반환 |
| UI → Rust | `invoke("delete_smart_playlist(name)")` | 스마트 재생목록 삭제(대소문자 무시) |
| UI → Rust | `invoke("export_m3u(path)" / "import_m3u(path)")` | M3U 저장 / 불러오기(성공 시 경로를 `m3uPaths`에 기억, 최근 순·중복 제거) |
| UI → Rust | `invoke("sync_m3u_paths")` | 기억한 M3U 파일 중 사라진 항목을 정리·저장하고 남은 경로 배열 반환 |
| UI → Rust | `invoke("set_skin(id)")` / `invoke("get_skin_bundle")` / `invoke("get_skin_bundle_for(id)")` | 스킨 선택 / 활성·임의 스킨+에셋 로드 |
| UI → Rust | `invoke("open_skin_editor_window")` | 스킨 메이커를 별도 `skin-editor` Tauri 창(라벨 `skin-editor`)으로 열기 — 메인 창은 유지 |
| UI → Rust | `invoke("save_skin(skinJson, assets)")` | 스킨 메이커 저장(검증 후 `<실행 파일 폴더>/skins/<id>/`에 기록, 내장/예약 id 거부) |
| UI → Rust | `invoke("delete_skin(id)")` | 사용자 스킨 삭제(내장 id 거부) — `<실행 파일 폴더>/skins/<id>` 폴더를 Windows 휴지통으로 이동, 활성 스킨이었으면 기본 Modern으로 폴백 |
| Rust → UI | `skin-editor:palette` | 편집기 초안 크롬 팔레트 `ChromePreviewState \| null` — 메인 창 주변 UI 실시간 미리보기 적용/해제 |
| Rust → UI | `skin-editor:saved` | `{ id, name }` — 편집기에서 저장 완료 시 메인 창이 새 스킨 번들을 다시 로드 |
| UI → Rust | `invoke("set_plugin_enabled(id, enabled)")` | DSP 활성/비활성(로드·검증 후 체인 재구성) 또는 시각화 활성/비활성 |
| UI → Rust | `invoke("set_plugin_param(pluginId, paramId, value)")` | DSP 파라미터 저장 + 라이브 체인 반영 |
| UI → Rust | `invoke("get_visualizer_script(id)")` | 시각화 플러그인 JS 소스 |
| UI → Rust | `invoke("set_replay_gain_mode(mode)")` | ReplayGain 모드(off/track/album) |
| UI → Rust | `invoke("quit_app")` | 창 상태 저장 후 앱 완전 종료 (`Ctrl+Q`) |
| UI → Rust | `invoke("set_watch_folders(enabled)")` | 폴더 변경 감시 on/off (설정 저장, 호스트 루프가 감시자 동기화) |
| UI → Rust | `invoke("cancel_scan")` | 진행 중인 초기 백그라운드 스캔 취소 요청 → 스캔 중이었는지 `bool` 반환(부분 트랙 유지) |
| UI → Rust | `invoke("save_custom_template(name, elementJson)")` | 사용자 컨테이너 템플릿(심볼) 저장/덮어쓰기(검증 후) → 전체 목록 반환 |
| UI → Rust | `invoke("delete_custom_template(name)")` | 사용자 컨테이너 템플릿 삭제(대소문자 무시) → 남은 목록 반환 |
| UI → Rust | `invoke("get_autostart")` / `invoke("set_autostart(enabled)")` | 로그인 시 자동 시작 조회 / 등록·해제(실제 OS 상태 반환) |
| UI → Rust | `invoke("app_version")` | 현재 앱 버전 문자열 |
| UI → Rust | `invoke("check_update")` | 업데이트 확인 → 최신이면 `null`, 새 버전이면 `UpdateInfo { currentVersion, version, notes, date, target }` |
| UI → Rust | `invoke("install_update")` | 업데이트 재확인 → 다운로드·서명 검증·설치기 실행(Windows는 설치기 실행 후 종료) |
| Rust → UI | `updater:progress` | `{ phase: "downloading", downloaded, total }` / `{ phase: "installing", downloaded: 0, total: null }` |
| Rust → UI | `player:state` | `PlayerState` (stateSeq, scanning, scanProgress, status, currentTrack, queue, sources, repeatMode, shuffle, eqEnabled, eqGains, playlistView, libraryView, libraryWidth, appearance, closeToTray, trackColors, portable, storageDir, confirmDelete, deleteToTrash, smartPlaylists, m3uPaths, customTemplates, activeSkin, skins, plugins, activeVisualizer, replayGain …) |
| Rust → UI | `player:position` | `{ positionMs, durationMs }` (~10Hz 앵커) |
| Rust → UI | `player:spectrum` | 32개 밴드 값 배열 (재생 중 ~30Hz) |

타입은 `crates/app-core/src/lib.rs`와 `src/lib/ipc/types.ts`를 수동 동기화합니다.

## 플러그인 만들기 (WASM · ABI v1)

- 예제 소스: `plugins-src/example-dsp/` (독립 crate, std 사용, `#[no_mangle] extern "C"` exports)
- 빌드:
  ```powershell
  rustup target add wasm32-unknown-unknown
  cargo build --manifest-path plugins-src\example-dsp\Cargo.toml --target wasm32-unknown-unknown --release
  # 산출물을 plugins\example-dsp\plugin.wasm 으로 복사 (내장 예제는 여기서 include_bytes)
  ```
- 사용자 플러그인: `%APPDATA%\com.momsory.desktop\plugins\<id>\plugin.json` + 파일 (폴더명 = manifest `id`).
  - DSP: `plugins/example-dsp/plugin.json` 참고 — `kind:"dsp"`, `wasm:"plugin.wasm"`, 선택 `params:[{id,name,min,max,default,step,unit?}]`
  - 시각화: `plugins/example-visualizer/plugin.json` 참고 — `kind:"visualizer"`, `entry:"visualizer.js"` (파라미터 없음)
  - 액션(우클릭 메뉴): `plugins/album-cover-finder/plugin.json` 참고 — `kind:"action"`, `action:"cover-finder"`, `menuLabel:"커버 찾기"` (파라미터 없음). 활성화하면 곡 우클릭 메뉴에 해당 라벨이 추가되며 백엔드 내장 액션(현재 `cover-finder`: iTunes 검색 → 곡 폴더에 `cover.jpg`/`cover.png` 저장, 동일 이름 존재 시 `cover-YYYY-MM-DD-N`으로 보존 → 최신 날짜·번호 우선으로 커버 즉시 갱신)을 실행합니다
  - 아날로그 VU(우클릭 스킨 변경): `plugins/vumeter/` 참고 — `kind:"vumeter"` (파라미터 없음). `plugins/vumeter/` 폴더에 AIMP Analog VU 스킨 `meter1.zip`, `meter2.zip` … 또는 압축을 푼 스킨 폴더(`skin.ini` 포함)를 넣으면 내장 `meter1`/`meter2`와 함께 목록에 나타나며, Now Playing에 표시된 미터를 우클릭해 선택합니다
  - 사이드바 **플러그인** → 스위치 ON, DSP는 슬라이더로 파라미터 조절
- DSP ABI v1: imports **0개** (WASI 없음). exports는 `memory`, `plugin_abi_version`, `alloc`, `process`, (파라미터 사용 시) `set_param(i32, f32) -> i32`. 샘플은 인터리브 f32(LE), 입출력 버퍼 분리, 0 반환 시 성공. 연료 초과·트랩·비정상 반환 시 자동 우회됩니다.
- 시각화 API: Web Worker에서 `function onFrame(data)` 정의. `data = { bars: number[32], width, height, dpr, playing, time }` (CSS px 기준).
  반환값은 Canvas 명령 배열: `["rect",x,y,w,h,fill,radius?]`, `["vgradient",x,y,w,h,top,bottom,radius?]`, `["circle",x,y,r,fill]`, `["ring",x,y,r,stroke,lineWidth]`, `["line",x1,y1,x2,y2,stroke,lineWidth]`, `["polyline",[x,y,...],stroke,lineWidth]`, `["text",text,x,y,font,fill,align?]` (프레임당 최대 512개, 좌표/색상은 검증 후 실행).

## 다음 단계 (로드맵)

1. **플러그인 확장**: Component Model(WIT)로의 이행, 데이터소스/UI 플러그인 타입, 시각화 파라미터, 플러그인 Reload/폴더 열기 버튼
2. **스킨 고도화**: 사용자 템플릿(심볼) 라이브러리 파일 export/import, 컨테이너 템플릿 편집 UI(토큰 매핑 미리보기), 캔버스 스냅 가이드·정렬, 에디터에서 프리뷰 상태/커스텀 픽스처 미리보기, 세로 반응형 비율(가중치) 설정
3. **오디오 (다음 최우선)**: **WASAPI 배타 모드**(전용 출력 백엔드·포맷 협상), **크로스페이드**(엔진 2스트림 페이드 믹싱·경계 핸드오프 확장), 피치·템포, ReplayGain 프리앰프/클리핑 방지 옵션
4. **플랫폼 고도화**: GitHub Actions 실제 릴리스 푸시 검증(저장소 Secrets 등록 후), 설치된 사본에서 NSIS 자동 업데이트 실측, 업데이트 자동 확인 주기 설정, 사용자 지정 전역 단축키, MPRIS(Linux)/macOS Now Playing
5. **라이브러리/검색**: 스캔 일시정지/재개, 워커 기반 증분 인덱싱, 스마트 재생목록 이름 변경·정렬 규칙 저장·순서 편집, 검색 히스토리
