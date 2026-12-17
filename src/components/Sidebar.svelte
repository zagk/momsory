<script lang="ts">
  import { player } from "../lib/player.svelte";
  import { formatTime } from "../lib/format";
  import type { Track } from "../lib/ipc/types";

  type FolderGroup = {
    key: string;
    label: string;
    items: { track: Track; index: number }[];
  };

  let collapsed = $state<Record<string, boolean>>({});

  function leafName(path: string): string {
    const parts = path.split(/[\\/]/).filter(Boolean);
    return parts.length > 0 ? parts[parts.length - 1] : path;
  }

  const groups: FolderGroup[] = $derived.by(() => {
    const map = new Map<string, FolderGroup>();
    player.state.queue.forEach((track, index) => {
      let group = map.get(track.folderKey);
      if (!group) {
        const label =
          track.folderLabel === "." ? leafName(track.folderKey) : track.folderLabel;
        group = { key: track.folderKey, label, items: [] };
        map.set(track.folderKey, group);
      }
      group.items.push({ track, index });
    });
    return [...map.values()];
  });

  const sourceSummary = $derived.by(() => {
    const sources = player.state.sources;
    if (sources.length === 0) return null;
    const names = sources.map((source) => leafName(source));
    return names.length === 1 ? names[0] : `${names[0]} 외 ${names.length - 1}개`;
  });

  function toggle(key: string) {
    collapsed = { ...collapsed, [key]: !collapsed[key] };
  }

  const enabledPluginCount = $derived(
    player.state.plugins.filter((plugin) => plugin.enabled).length,
  );

  const scanPercent = $derived.by(() => {
    const progress = player.state.scanProgress;
    if (!progress || progress.total <= 0) return null;
    return Math.max(0, Math.min(100, Math.round((progress.scanned / progress.total) * 100)));
  });
</script>

<aside class="sidebar">
  <header class="brand">
    <div class="brand-mark" aria-hidden="true">▶</div>
    <div class="brand-text">
      <span class="brand-name">mom<span>sory</span></span>
      <span class="brand-sub">FOLDER AUDIO PLAYER</span>
    </div>
  </header>

  <button class="open-btn" onclick={() => player.chooseFolder()} disabled={player.scanning}>
    <svg
      width="15"
      height="15"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      stroke-width="2"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
    >
      <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />
      <path d="M12 11v5M9.5 13.5h5" />
    </svg>
    <span class="open-label">{player.scanning ? "폴더 추가 중…" : "음악 폴더 추가"}</span>
    <kbd class="open-kbd" title="폴더는 창으로 끌어다 놓아도 추가됩니다">드래그 OK</kbd>
  </button>

  <div class="library">
    <div class="section-head">
      <span>Library</span>
      <span class="count">
        {#if player.state.scanning && player.state.queue.length === 0}
          <span class="scan-label">
            {scanPercent !== null ? `불러오는 중… ${scanPercent}%` : "불러오는 중…"}
          </span>
        {:else}
          {player.state.queue.length}곡
        {/if}
      </span>
    </div>

    {#if player.state.queue.length === 0}
      {#if player.state.scanning}
        {@const progress = player.state.scanProgress}
        <div class="empty scanning" role="status" aria-live="polite">
          <span class="scan-bar" class:determinate={scanPercent !== null}>
            <i style={scanPercent !== null ? `width:${scanPercent}%` : undefined}></i>
          </span>
          저장된 음악 폴더의 라이브러리를 불러오는 중…
          {#if progress && progress.total > 0}
            <div class="scan-detail">{progress.scanned} / {progress.total}곡</div>
          {/if}
        </div>
      {:else}
        <div class="empty">
          폴더를 추가하거나 창으로 폴더를 끌어다 놓으면<br />
          하위 폴더의 오디오 파일을 불러옵니다.
        </div>
      {/if}
    {:else}
      <div class="root-path" title={player.state.sources.join("\n")}>
        <span class="root-icon" aria-hidden="true">▸</span>{sourceSummary}
      </div>
      <div class="tree">
        {#each groups as group (group.key)}
          <div class="dir">
            <button
              class="dir-head"
              onclick={() => toggle(group.key)}
              aria-expanded={!collapsed[group.key]}
              title={group.key}
            >
              <span class="chevron" class:collapsed={collapsed[group.key]}>▾</span>
              <span class="folder-icon" aria-hidden="true">
                <svg
                  width="13"
                  height="13"
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  stroke-width="2"
                  stroke-linejoin="round"
                >
                  <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />
                </svg>
              </span>
              <span class="dir-name">{group.label}</span>
              <span class="dir-count">{group.items.length}</span>
            </button>

            {#if !collapsed[group.key]}
              <ul class="tracks">
                {#each group.items as item (item.track.id)}
                  <li>
                    <button
                      class="track-btn"
                      class:active={player.state.currentIndex === item.index}
                      onclick={() => player.playIndex(item.index)}
                      title={`${item.track.title}\n${item.track.fileName}`}
                    >
                      {#if player.state.currentIndex === item.index}
                        <span
                          class="playing-dot"
                          class:paused={player.state.status !== "playing"}
                        ></span>
                      {:else}
                        <span class="dot"></span>
                      {/if}
                      <span class="track-title">{item.track.title}</span>
                      <span class="track-time">
                        {item.track.durationMs > 0 ? formatTime(item.track.durationMs) : "--:--"}
                      </span>
                    </button>
                  </li>
                {/each}
              </ul>
            {/if}
          </div>
        {/each}
      </div>
    {/if}
  </div>

  <button class="plugins-entry" onclick={() => player.openPluginPanel()} title="WASM DSP 플러그인 관리">
    <span class="plugins-title">
      <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round" aria-hidden="true">
        <path d="M9 3v4M15 3v4M7 7h10v5a5 5 0 0 1-5 5 5 5 0 0 1-5-5zM12 17v4" />
      </svg>
      플러그인
    </span>
    <span class="plugins-count">{enabledPluginCount}/{player.state.plugins.length} 사용</span>
  </button>

  <div class="prefs" aria-label="환경 설정">
    <label class="pref" title="로그인할 때 momsory를 트레이에서 자동으로 시작합니다">
      <span class="pref-name">로그인 시 자동 시작</span>
      <input
        type="checkbox"
        class="pref-switch"
        checked={player.autostart}
        onchange={(event) => player.setAutostart((event.currentTarget as HTMLInputElement).checked)}
      />
    </label>
    <label class="pref" title="추가한 음악 폴더를 감시해 파일이 추가·삭제되면 재생목록에 자동 반영합니다">
      <span class="pref-name">폴더 변경 감시</span>
      <input
        type="checkbox"
        class="pref-switch"
        checked={player.state.watchFolders}
        onchange={(event) => player.setWatchFolders((event.currentTarget as HTMLInputElement).checked)}
      />
    </label>
  </div>

  <div class="skin-picker">
    <label class="skin-label" for="skin-select">Skin</label>
    <select
      id="skin-select"
      value={player.state.activeSkin}
      onchange={(event) => player.setSkin((event.currentTarget as HTMLSelectElement).value)}
      title="플레이어 스킨 선택 (사용자 스킨은 앱 설정 폴더의 skins/<id>/ 에 추가)"
    >
      {#each player.state.skins as item (item.id)}
        <option value={item.id}>{item.name}</option>
      {/each}
    </select>
    <button
      class="skin-edit"
      onclick={() => player.openSkinEditor()}
      title="스킨 메이커 열기 (편집·제작)"
      aria-label="스킨 메이커 열기"
    >편집</button>
  </div>

  <footer class="sidebar-foot">
    <span class="foot-keys"><kbd>Space</kbd> 재생 / 일시정지</span>
    <button
      class="update-open"
      onclick={() => player.openUpdater()}
      title="새 버전 확인 및 자동 업데이트"
      aria-label="업데이트 확인"
    >업데이트</button>
  </footer>
</aside>

<style>
  .sidebar {
    display: flex;
    flex-direction: column;
    min-height: 0;
    background: linear-gradient(180deg, #121820, #0e1319);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    overflow: hidden;
  }

  .brand {
    display: flex;
    align-items: center;
    gap: 11px;
    padding: 18px 16px 14px;
  }

  .brand-mark {
    width: 36px;
    height: 36px;
    flex: none;
    display: grid;
    place-items: center;
    border-radius: 10px;
    background: linear-gradient(135deg, #ffb43a, #ff6a00);
    color: #1a1208;
    font-size: 13px;
    box-shadow: 0 6px 18px rgba(255, 122, 24, 0.25);
  }

  .brand-text {
    display: flex;
    flex-direction: column;
    gap: 1px;
    min-width: 0;
  }

  .brand-name {
    font-size: 19px;
    font-weight: 700;
    letter-spacing: -0.02em;
    line-height: 1.1;
  }

  .brand-name span {
    color: var(--accent);
  }

  .brand-sub {
    font-family: var(--mono);
    font-size: 8.5px;
    letter-spacing: 0.2em;
    color: var(--dim);
  }

  .open-btn {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 7px;
    margin: 2px 14px 12px;
    padding: 10px 10px;
    border-radius: 10px;
    border: 1px solid rgba(255, 164, 43, 0.35);
    background: var(--accent-soft);
    color: #ffc46b;
    font-size: 13px;
    font-weight: 600;
    transition: background 0.15s, border-color 0.15s;
  }

  .open-btn:hover:not(:disabled) {
    background: rgba(255, 164, 43, 0.2);
    border-color: rgba(255, 164, 43, 0.55);
  }

  .open-label {
    white-space: nowrap;
  }

  .open-kbd {
    margin: 0 0 0 2px;
    font-family: var(--mono);
    font-size: 8.5px;
    font-weight: 500;
    color: rgba(255, 196, 107, 0.7);
    border: 1px solid rgba(255, 164, 43, 0.25);
    background: rgba(255, 164, 43, 0.08);
    border-radius: 4px;
    padding: 1px 4px;
    white-space: nowrap;
  }

  .library {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    padding: 0 8px;
  }

  .section-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 8px 8px 6px;
    font-size: 10.5px;
    font-weight: 700;
    letter-spacing: 0.12em;
    text-transform: uppercase;
    color: var(--muted);
  }

  .section-head .count {
    font-family: var(--mono);
    font-size: 10.5px;
    font-weight: 500;
    letter-spacing: 0;
    color: var(--dim);
  }

  .root-path {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 0 8px 8px;
    color: #b9c6d6;
    font-size: 12px;
    font-weight: 600;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .root-icon {
    color: var(--accent);
    font-size: 11px;
  }

  .tree {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding-bottom: 8px;
  }

  .dir + .dir {
    margin-top: 2px;
  }

  .dir-head {
    width: 100%;
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 7px 8px;
    border-radius: 8px;
    color: #c3cedc;
    font-size: 12.5px;
    font-weight: 600;
    text-align: left;
    transition: background 0.12s;
  }

  .dir-head:hover {
    background: rgba(255, 255, 255, 0.04);
  }

  .chevron {
    width: 10px;
    flex: none;
    color: var(--dim);
    font-size: 11px;
    transition: transform 0.15s;
  }

  .chevron.collapsed {
    transform: rotate(-90deg);
  }

  .folder-icon {
    display: grid;
    place-items: center;
    color: #8b9bb0;
    flex: none;
  }

  .dir-name {
    flex: 1;
    min-width: 0;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .dir-count {
    font-family: var(--mono);
    font-size: 10px;
    font-weight: 500;
    color: var(--dim);
    background: #18212b;
    border-radius: 999px;
    padding: 1px 6px;
    flex: none;
  }

  .tracks {
    list-style: none;
    margin: 0 0 4px;
    padding: 0 0 0 12px;
  }

  .track-btn {
    width: 100%;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 6px 8px;
    border-radius: 7px;
    color: #aab7c8;
    font-size: 12.5px;
    text-align: left;
    transition: background 0.12s, color 0.12s;
  }

  .track-btn:hover {
    background: rgba(255, 255, 255, 0.045);
    color: var(--text);
  }

  .track-btn.active {
    background: var(--accent-soft);
    color: #ffd08a;
  }

  .dot,
  .playing-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    flex: none;
  }

  .dot {
    background: transparent;
  }

  .playing-dot {
    background: var(--accent);
    box-shadow: 0 0 8px var(--accent);
  }

  .playing-dot.paused {
    background: #8a97a8;
    box-shadow: none;
  }

  .track-title {
    flex: 1;
    min-width: 0;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .track-time {
    font-family: var(--mono);
    font-size: 10.5px;
    color: var(--dim);
    flex: none;
  }

  .track-btn.active .track-time {
    color: rgba(255, 208, 138, 0.75);
  }

  .empty {
    padding: 18px 10px;
    text-align: center;
    color: var(--dim);
    font-size: 12.5px;
    line-height: 1.65;
  }

  .empty.scanning {
    color: #b9c6d6;
  }

  .scan-label {
    color: var(--accent);
  }

  .scan-detail {
    margin-top: 4px;
    font-family: var(--mono);
    font-size: 10.5px;
    color: #93a4b8;
  }

  .plugins-entry {
    flex: none;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    margin: 0 14px 10px;
    padding: 8px 10px;
    border-radius: 9px;
    background: #101821;
    border: 1px solid #1d2733;
    color: #9fb0c4;
    font-size: 11.5px;
    font-weight: 600;
    transition: color 0.12s, border-color 0.12s, background 0.12s;
  }

  .plugins-entry:hover {
    color: #fff;
    background: #16202b;
    border-color: #2a3848;
  }

  .plugins-title {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .plugins-title svg {
    color: #7f93a9;
  }

  .plugins-count {
    font-family: var(--mono);
    font-size: 9.5px;
    font-weight: 500;
    color: var(--dim);
    white-space: nowrap;
  }

  .prefs {
    flex: none;
    display: grid;
    gap: 1px;
    padding: 6px 14px 8px;
    border-top: 1px solid var(--border-soft);
  }

  .pref {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 5px 0;
    color: #93a4b8;
    font-size: 11.5px;
    cursor: pointer;
    user-select: none;
    transition: color 0.12s;
  }

  .pref:hover {
    color: #d7e2ee;
  }

  .pref-switch {
    appearance: none;
    -webkit-appearance: none;
    position: relative;
    flex: none;
    width: 30px;
    height: 16px;
    margin: 0;
    border-radius: 999px;
    background: #1c2530;
    border: 1px solid #2c3948;
    cursor: pointer;
    transition: background 0.15s, border-color 0.15s;
  }

  .pref-switch::after {
    content: "";
    position: absolute;
    top: 2px;
    left: 2px;
    width: 10px;
    height: 10px;
    border-radius: 50%;
    background: #7b8ca0;
    transition: transform 0.15s, background 0.15s;
  }

  .pref-switch:checked {
    background: rgba(255, 164, 43, 0.28);
    border-color: rgba(255, 164, 43, 0.6);
  }

  .pref-switch:checked::after {
    transform: translateX(14px);
    background: #ffbe5c;
  }

  .pref-switch:focus-visible {
    outline: 2px solid rgba(255, 164, 43, 0.55);
    outline-offset: 2px;
  }

  .skin-picker {
    flex: none;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 10px 14px;
    border-top: 1px solid var(--border-soft);
  }

  .skin-label {
    flex: none;
    font-family: var(--mono);
    font-size: 9.5px;
    font-weight: 700;
    letter-spacing: 0.1em;
    text-transform: uppercase;
    color: var(--muted);
  }

  .skin-picker select {
    flex: 1;
    min-width: 0;
    height: 30px;
    padding: 0 8px;
    border-radius: 8px;
    background: #0d1217;
    border: 1px solid #202b37;
    color: #c6d2e0;
    font-size: 12px;
    outline: none;
    cursor: pointer;
  }

  .skin-picker select:focus-visible {
    border-color: rgba(255, 164, 43, 0.55);
  }

  .skin-picker option {
    background: #0f151c;
    color: #e6edf5;
  }

  .skin-edit {
    flex: none;
    height: 30px;
    padding: 0 9px;
    border-radius: 8px;
    background: #121922;
    border: 1px solid #202b37;
    color: #93a4b8;
    font-size: 11px;
    font-weight: 600;
    transition: color 0.12s, border-color 0.12s, background 0.12s;
  }

  .skin-edit:hover {
    color: #ffd08a;
    border-color: rgba(255, 164, 43, 0.4);
    background: rgba(255, 164, 43, 0.06);
  }

  .sidebar-foot {
    flex: none;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 10px 14px;
    border-top: 1px solid var(--border-soft);
    color: var(--dim);
    font-size: 11px;
  }

  .foot-keys {
    white-space: nowrap;
  }

  .update-open {
    flex: none;
    height: 22px;
    padding: 0 8px;
    border-radius: 6px;
    background: #131c26;
    border: 1px solid #243140;
    color: #9fb0c4;
    font-size: 10.5px;
    font-weight: 600;
  }

  .update-open:hover {
    background: #1a2632;
    border-color: rgba(255, 164, 43, 0.45);
    color: #ffd08a;
  }

  kbd {
    font-family: var(--mono);
    font-size: 10px;
    color: #a8b6c8;
    background: #1c2530;
    border: 1px solid #2a3644;
    border-radius: 4px;
    padding: 1px 5px;
    margin-right: 4px;
  }
</style>
