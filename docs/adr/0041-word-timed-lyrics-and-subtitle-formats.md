# 逐字歌詞與 SRT／ASS 字幕格式

狀態：已採納並實作。資料模型、yrc 逐字、AMLL QRC 純文字解析與查詢（D6）、SRT、ASS 子集、增強型 LRC 讀寫、內容偵測、本機歌詞順序、播放頁逐字高亮（D8），以及 Windows 原生工作列／浮動歌詞與 Android 浮動歌詞的逐字顯示（D10，第 5.3 節；5.4、5.5 為其後的透明度與字重修訂）都已實作。尚未實作：TTML、WebVTT 檔案格式（SRT 解析器只接受 WebVTT 的 cue 版面）、ID3 SYLT，以及連續模式加卡拉 OK 變色（見「待使用者決定」）。第 5.1、5.2 節是當時的研究，保留為歷史。

相關：[ADR 0029](0029-lyric-cue-lead.md)（換行提前）、[ADR 0030](0030-rust-chinese-script-conversion.md)（簡繁轉換）、[ADR 0032](0032-floating-lyrics.md)（浮動歌詞）、[ADR 0034](0034-native-lyrics-rendering-research.md)（原生繪製）、[ADR 0040](0040-library-sync-and-local-lyrics-data.md)（本機歌詞資料）

## 背景

模型原本只有行級時間。網易雲 provider 已取回 yrc（逐字），但只摺成行；QQ 的 qrc 是密文，以 base64 原樣保存。本機旁檔只認 `.lrc`，內嵌歌詞一律當 LRC 解析，所以 USLT 裡放 SRT／ASS 原文時，播放頁會顯示 `00:00:01,000 --> …`、`Dialogue:` 等原始行，而且這些文字還會擋住自動線上搜尋。

## 決策

### D1 本機歌詞順序（沒有手動選擇時）

1. 內嵌歌詞（音訊檔標籤：ID3 USLT、Vorbis `LYRICS`、MP4 `©lyr`、APEv2 `Lyrics`）。
2. 歌曲旁的同名旁檔（同資料夾、主檔名不分大小寫）：`.lrc` > `.qrc` > `.ass` > `.srt`。
3. 都沒有才自動線上搜尋。

- 內容可解析就算有，純文字也算（純文字會贏過旁檔）；看起來像字幕卻解析不出任何行（`LyricsContent::Unusable`）算沒有，往下一個來源找。
- 手動選擇照舊固定。本機手動選擇只存來源參照，每次重讀。
- 「不再搜尋」（使用者核准的意義）只關掉第 3 步：這首歌不再自動線上搜尋。資料庫存的仍是原本的空白手動列（`cleared:` 候選，`lyrics_service.rs` 的 `save_cleared_sentinel`），沒有遷移；每次載入照第 1、2 步讀檔案當下的內嵌與旁檔，有就照常顯示（狀態 `ready`），都沒有才回 `cleared`：不顯示、不自動搜尋，播放頁收起歌詞欄（`lyricsRemoved`）。移除後命令直接回傳這次載入的結果，所以檔案自己有歌詞時畫面照常顯示它們。手動搜尋照常可用，手動選擇取代這個狀態。理由：使用者移除的是線上找到的歌詞，檔案後來加入的內嵌歌詞或旁檔應該照常出現（檔案是真相）。
- 歌詞選擇清單的本機候選也依這個順序排：內嵌在前，旁檔在後。
- 所有平台同一份規則，每次都讀檔案當下內容（ADR 0040）：`player_core::find_local_lyrics`（`local_lyrics.rs`），平台只注入檔案存取（`LyricFiles`）；資料庫只提供旁檔的位置（`track_lyric_sidecars`）。細節見下方「D1a 共用查找規則」。設定 `lyricsLocalSearch`＝`{sidecar}`（預設開）只管自動查詢的旁檔：內嵌歌詞永遠讀（便宜），旁檔關閉時自動查詢不讀旁檔檔案。手動動作（候選清單、選取本機候選、讀取指向本機的手動選擇）一律讀所有種類，不看這個開關（開關一律只管自動，見 D11）。

### D1a 共用查找規則（Windows 與 Android 合併）

原本 Windows（`player-platform-windows` 的 `find_lyrics_of_kinds`）與 Android（`lyrics_service.rs` 的 `android_find_all_lyrics`、`remote_media.rs` 的 `remote_lyric_texts`）各有一份，行為有差：旁檔名稱 Windows 靠檔案系統不分大小寫、Android 精確比對（同一個資料夾在兩平台可能找到不同旁檔）；超過上限 Windows 只在沒找到時回報、Android 找到了也回報；Android 本機旁檔會跟隨符號連結、非 UTF-8 以替代字元顯示、遠端記下的旁檔不檢查來源。使用者定案合併成一份：`player_core::find_local_lyrics`，平台只以 `LyricFiles` 注入「怎麼開檔」（標籤讀取器、開本機音訊檔、列資料夾、開旁檔、舊 `content://`、遠端提供者）。

- 旁檔名稱：列出資料夾，主檔名以 Unicode 小寫比對、副檔名不分大小寫（與同步 `fs_scan`／`WindowsMediaIndex`／`RemoteMediaIndex` 的比對相同），所以同一個資料夾在不分大小寫（NTFS）與分大小寫（ext4／f2fs／FUSE）的檔案系統找到同一個旁檔。排序：副檔名順位 → 主檔名與歌曲大小寫完全相同者 → 檔名（程式碼點順序）。邊界：同資料夾同時有 `a.lrc` 與 `A.LRC`（只可能出現在分大小寫的檔案系統）時，與歌曲同大小寫的勝；兩者都不同大小寫時取檔名排序在前者。資料夾列不出時退回試四個 `<主檔名>.<副檔名>` 與同步記下的檔案（精確檔名）。代價：每次查找列一次資料夾，取代原本四次 stat。
- 遠端：不列資料夾（列表不經磁碟快取，伺服器關閉時就沒有），只問四個 `<主檔名>.<副檔名>` 與同步記下的檔案（同來源、同資料夾；精確比對，分大小寫的 WebDAV 上 `Song.LRC` 不等於 `song.lrc`），兩平台相同。
- 大小上限：超過 2 MiB 的文字不讀；只有什麼都沒找到時才回報（「本機歌詞檔超過 2 MiB 限制。」），因為那時它是沒有歌詞的原因；找到了就沒有要告訴使用者的事。遠端旁檔以一次 `open_cached` 的長度判斷，不再為了判斷超過上限而再開一次。
- 遠端中斷：同一次查找中第一個網路錯誤（`is_remote_network_error`）後不再向任何伺服器發請求；本機檔案先讀，不受影響。查找一律在背景工作（`spawn_blocking`）執行，不在非同步執行緒或資料庫鎖內（ADR 0026）。
- 檔案安全：音訊檔與旁檔都只開一般檔案、不跟隨連結（Windows 拒絕所有 reparse point，含雲端預留位置；其他平台拒絕符號連結），旁檔的正規化路徑必須在歌曲的資料夾內。這是同一條規則在兩種檔案系統上的實作，不是平台規則。
- 旁檔內容必須是 UTF-8（去 BOM）；不是就視同沒有，往下一個候選或線上找（原本 Android 以替代字元顯示亂碼，會擋掉線上搜尋）。
- 定位順序：同一種類內本機檔案先於遠端；舊 Android `content://` 只在曲目沒有任何本機檔能開時才讀（它會把整首複製到快取）。
- 臨時曲庫（ADR 0062）的曲目經同一條 `lyrics_database_for_track` → `read_local_lyrics` 路徑，規則相同。

旁檔之間取 `.lrc` > `.qrc` > `.ass` > `.srt`，理由：
- `.lrc` 是歌詞專用格式，最可能就是使用者為這首歌準備的；
- ASS 有 `\k` 逐字，又常帶雙語樣式；
- SRT 只有行級。

同一首歌有多個旁檔時，掃描器只記下排序最前的一個（`player_core::lyric_sidecar_rank`、`LYRIC_SIDECAR_EXTENSIONS`）。`track_lyric_sidecars` 一首一列、只記檔名。這個排序不看內容：排序最前的旁檔即使解析不出歌詞，也不會改用下一個；只有來源尚未掃描過旁檔（`NotScanned`）時才在旁邊依序試下去。

### D2 內容偵測

`player_core::detect_lyric_format` 與 `parse_any_lyrics` 用於內嵌文字、旁檔與貼上／匯入，副檔名不參與判斷。偵測時先去 BOM、統一換行，再依序判斷：

1. 有 `[Script Info]`／`[Events]`／`Dialogue:` → ASS。
2. 有 `-->` → SRT（也接受 WebVTT 的 cue 版面）。
3. 行首 `[數字,數字]` 後接 `(` → yrc。
4. LRC 時間戳 → LRC。
5. 其餘 → 純文字。

ASS、SRT、yrc 解析不出任何行時回 `Unusable`。

現況補充：實際偵測順序是（加密的十六進位／Base64 整段內容 → `DetectedLyricFormat::Encrypted`，視為 `Unusable`）→ ASS → SRT → yrc → QRC（D6）→ LRC → 純文字。LRC 內的增強型字標記（`<mm:ss.xx>字`，A2 擴充）由 `parse_lrc` 讀成逐字（`enhanced_lrc_words`；沒有收尾時間戳的最後一個字在下一行起點結束，`close_open_enhanced_words`）；寫出由前端 `src/lib/lyrics-import.js` 的 `lyricsToText`（歌曲資訊面板「導入使用中歌詞」）負責，有逐字的行寫成增強型 LRC；沒有逐字但有自己結束時間的行寫成一個字 `[起點]<起點>整行<結束>`，讀回時是結束時間相同的單字行，結束時間因此保留；其他只有行級的維持原樣。

行結束時間（`LyricLine.end_ms`，DTO `endMs`）：檔案帶有時就讀，內嵌歌詞走同一組解析器。SRT＝cue 結束；ASS＝事件結束；yrc 與明文 QRC＝`[行起,行長]` 的行起＋行長（最後一個字結束更晚時取它）；增強型 LRC＝收尾時間戳（沒有收尾時間戳的行沒有結束）；一般 LRC 沒有。同時間的譯文／羅馬音行合併時保留原文行的結束。

### D3 SRT

- 每個 cue 是一行，保留起訖時間。
- 多行 cue 以空白接成一行；但某一行的文字系統與第一行明顯不同時（見 D9 的 `contrast_role`），從那一行起是額外行，依 D9 分類。
- 起點相同的不同 cue（成對 cue）合成一行，額外的 cue 依 D9 分類。
- 去掉 `<i>` 一類標記與 `{\an8}` 一類覆寫區塊，解碼 `&amp;` 等實體。
- 接受 BOM、CRLF、`.` 小數點、省略小時，也接受 cue 之間沒有空行。

### D4 ASS 子集（自寫）

- 只讀 `[Events]` 的 `Dialogue`，依 `Format:` 欄序取 `Start`／`End`／`Style`／`Text`；沒有 `Format:` 時用 v4+ 標準欄序。`Comment` 事件忽略。
- `\k`、`\K`、`\kf`、`\ko` 的時長（百分秒）成為逐字時間，以事件起點累加；第一個 `\k` 前的文字成為零長字。
- `\N`、`\n`、`\h` 變成空白（與 SRT 多行相同，以一行顯示）。
- 繪圖模式（`\p1`…）的內容丟棄，其餘覆寫標籤一律去掉。
- 起訖時間相差都在 ±50 ms 內、但 Style 不同的事件，是第一個事件的額外行，依 D9 分類（明確的 Style 名稱優先）；羅馬音的逐字存在 `romanization_words`。
- 不還原樣式。

函式庫查核：查 crates.io（只看中繼資料，未讀各 crate 的 LICENSE 檔，也未逐一確認 `\k` 支援）：

| crate | 版本 | 授權 | 備註 |
|---|---|---|---|
| `ass_parser` | 0.2.3 | MIT OR Apache-2.0 | 最後更新 2025-04 |
| `rassa-parse` | 0.7.1 | MIT | 2026-08 |
| `aspasia` | 0.2.1 | 0BSD | 2024-06 |
| `subtitler` | 2.9.0 | Apache-2.0 | 197 KB |

授權都可接受，但需求只是約 250 行的子集加逐字擷取。因此自寫（`crates/player-core/src/lyric_formats.rs`），不新增相依、不增加 Android 建置風險。

### D5 網易 yrc

- 端點改為 `/api/song/lyric/v1?…&lv=-1&kv=-1&tv=-1&rv=-1&yv=-1&ytv=-1&yrv=-1`，一次取回 `lrc`、`yrc`、`tlyric`、`romalrc`，以及對齊 yrc 的 `ytlrc`、`yromalrc`。
- `parse_yrc` 的規則：
  - 字時間是絕對毫秒；
  - 略過 JSON credit 行；
  - 字尾空白跟著字保留，所以行文字＝各字串接；
  - 零長字與只有時間的空字都保留；
  - 行尾＝max（行起＋行長，最後一字的結束）。
- yrc 取代 LRC 的條件（`yrc_matches_lrc`）：yrc 有逐字，行數至少是 LRC 的 80%（只計 yrc 第一行之後的 LRC 行），且最後一行起點相差小於 2 s。開頭的 credit 行時間在兩份資料中可以差數秒，所以不比對第一行。
- 譯文與羅馬音：先用 `ytlrc`／`yromalrc` 以行起點精確合併；仍空著的行，再以 `tlyric`／`romalrc` 找 ±300 ms 內最近的一行（`merge_lrc_auxiliary_nearest`）。
- `raw_karaoke` 保存原始 yrc（服務層包成 `{"yrc": …}` JSON）。讀取舊資料時，`restore_words_from_raw_karaoke` 依行起點與行文字把逐字補回，不改寫資料庫。

### D6 QQ qrc

不解密，QQ 官方端點維持行級。理由：繞過服務方的技術保護措施有法律疑慮（台灣著作權法第 80-2 條、DMCA §1201）；公開實作多為 GPL 或沒有授權；本專案原始碼公開。

App 實際送出的請求仍可用：`fcg_query_lyric_new.fcg?songmid=…&songid=…&qrc=1&trans=1&roma=1`，加上 Referer `https://y.qq.com/portal/player.html`。實測對搜尋得到的歌曲回 `retcode 0`，內含 LRC，`trans` 為空字串、沒有 `qrc` 欄位。不帶 Referer 時回 `-1310`。研究時 curl 得到的 `1101`，是未帶 App 的參數與 Referer 所致。

逐字來源是 AMLL TTML DB（`amll-dev/amll-ttml-db`，CC0）的 `qq-lyrics/<songmid>.qrc`，內容是明文 QRC（不是 QQ 的加密 payload），本專案自寫解析器（`player-core` 的 `parse_qrc`，不複製 LDDC、echo、myune_music 等 GPL/AGPL 專案的程式碼）：

- 格式：每行 `[行起,行長]` 後接 `文字(字起,字長)`；字時間為絕對毫秒，只符合「相對行起點」讀法時才換算；`(0,0)` 是空白佔位，其前文字併入前一個字（開頭的併入下一個字）；容忍 `<Lyric_1 LyricContent="…">` XML 外殼與實體；加密的十六進位/Base64 整段內容視為 `Unusable`，不解密。
- 偵測：`detect_lyric_format`/`parse_any_lyrics` 依內容辨識 QRC（在 yrc 之後、LRC 之前），旁檔 `.qrc` 排在 `.lrc` 之後、`.ass` 之前。
- 線上：使用者執行線上歌詞搜尋時，每批取得的 QQ 命中前 3 筆（依既有排序）各請求一次 `raw.githubusercontent.com/…/qq-lyrics/<mid>.qrc`（2 MiB 上限、5 秒逾時、mid 只允許英數與 `_-`）；404、錯誤、逾時、過大、無逐字行都靜默視為沒有，不影響搜尋。命中則新增候選 `qqmusic-amll:<mid>`（provider 仍為 QQ，`has_word_synced_lyrics`），譯文與羅馬音從同一首的一般 QQ 候選以行起點 ±300 ms 借用（不解析 TTML）。同分時逐字候選排在行級候選之前（`rank_lyric_candidates`），因此自動套用門檻不變、同 mid 時優先逐字。
- 授權理由：該資料庫為 CC0，但歌詞本身的權利屬權利人，所以不內建任何歌詞，也不在曲庫同步時抓取，只在使用者主動搜尋歌詞時才連線。

### D7 資料模型

- 新增 `LyricWord { start_ms, end_ms, text }`。
- `LyricLine` 新增 `end_ms`（各格式的來源見 D2 現況補充）、`words`、`romanization_words`，都是 `serde(default)`，空值不序列化。舊的 `track_lyrics` JSON 原樣可讀，不需 schema 遷移。
- `has_word_synced_lyrics` 只看 `words`：QQ 候選不再被標為逐字。
- DTO：`LyricLineDto` 新增 `endMs`、`words: [{s,e,t}]`（短鍵）、`wordsTraditional`、`romanizationWords`。
- 簡繁轉換（`traditional_word_texts`）：整行轉一次再依 char 索引切回各字，保留詞組轉換（头发 → 頭髮）；字數改變時退回逐字轉換。有逐字時，`textTraditional` 等於轉換後各字串接。

### D8 播放頁逐字高亮

- 目前行維持白色（`--text`）。一整行只有**一條**主色 `var(--accent)` 的邊界由左到右掃過（柔邊各 0.15 em），沿 D10 的卡拉 OK 平滑曲線移動，柔邊兩端完全進出（第一個字開始時整行沒有主色、最後一個字結束起整行主色，D10 的 `karaoke_edge_centre`），主題變更即時生效。已唱過的部分維持主色直到換行（卡拉 OK；曾經是字結束就回白色，使用者認為閃得太快而改掉），尚未唱的維持白色。`prefers-reduced-motion` 時不掃，字一開始唱整個字就是主色並維持（硬邊）。換行後舊行回到一般非目前行樣式。
- 沒有逐字但有自己結束時間（`endMs` 晚於起點：SRT／ASS cue、yrc／QRC 行）的行，視為一個從行起點到行結束、涵蓋整行的字，走同一條 `karaokeLineAnimation` 路徑（`karaokeWordsOf`；減少動態時與單字行相同，起點時整行變主色）（使用者核准）。既沒有逐字也沒有結束時間的行維持整行高亮；其他行的顏色與透明度規則不變。
- 做法（修訂，使用者核准：文字只畫一次，上色只靠合成器的 transform 動畫；純計算在 `lyrics-word-highlight.js`，`LyricsView.svelte` 的 `karaokeLine` 只量矩形並建立動畫；原文與羅馬音共用同一份；Windows 與 Android 同一份程式，沒有平台分支或功能偵測）：
  - 問題：原本整行是一個以 `background-clip: text` 裁到字形的「主色→`--text`」漸層，漸層位置是註冊過的自訂屬性 `--lyric-line-fill`，由 CSS 動畫推動，所以文字每一幀都在主執行緒重畫。NX809J 實測 WebView 繪製程序 CPU 約 52%、App 的 GPU 執行緒 CPU 約 10%。
  - 結構：目前行的 `<p class="… has-words">`（`position: relative`、`isolation: isolate`，原本的裁切框與版面尺寸不變）裡仍是行內 `<span class="lyric-karaoke">`，每個字一個 `<span class="lyric-word">`，留在版面流中（決定版面、供量測與輔助技術）。`karaokeLine` 在同一個 `p` 內加上 `aria-hidden` 的 `.lyric-karaoke-layers`（絕對定位、蓋住整行）：`.lyric-karaoke-group`（`isolation: isolate`）內有文字色層 `.lyric-karaoke-base` 與主色層 `.lyric-karaoke-accent`（`mix-blend-mode: plus-lighter`）；每個視覺列在每一層各有一個「窗」`.lyric-karaoke-window`（`overflow: hidden`）與窗內的靜態文字副本。
  - 動畫：窗做 `translateX`，窗內副本做相反方向等量的 `translateX`（同一組關鍵影格時間與同一個 `currentTime`），所以字在螢幕上不動，只有窗的邊界在走；只動 transform 與不透明度，全部交給合成器。
  - 柔邊：窗套靜態 `mask-image` 線性漸層，寬 2e（e＝`--lyric-line-edge`＝0.15 em，與 D10 的 `KARAOKE_EDGE_EM` 同值，`tests/lyrics-karaoke-edge.test.mjs`；`karaokeLine` 讀計算值後寫成 `--lyric-karaoke-band`）。文字色窗由左端透明漸變到不透明、主色窗到右端漸變為透明，兩者互補；主色層以 `plus-lighter` 與文字色層相加，柔邊內每個像素是「主色×m＋文字色×(1−m)」，字緣不會疊兩次，描邊（兩層副本都繼承同一個 `-webkit-text-stroke`）也以同樣方式相加。
  - 幾何（`karaokeRowFrames`、`karaokeLineCentres`、`karaokeWindowBoxes`、`karaokeWindowShift`、`karaokeWindowKeyframes`）：邊界座標 F 是「該處之前的字寬占整行字寬的比例」（各列依閱讀順序接成一條）。柔邊中心 x＝`karaokeEdgeCentre`(F×total, L, W, e)（D10 的共用規則；L、W 是曲線自己的範圍：第一點 F×total 到最後一點 F×total），從 L − e 走到 L ＋ W ＋ e。列內中心 q＝clamp(x − rowStart, −e, rowW + e)，total 是各列寬總和、rowStart 是該列之前各列寬的累計；文字色窗位移＝q、主色窗位移＝q − rowW。曲線各點（`karaokeLineAnimation` 的 `points`：建行時量一次各字寬，算出 D10 的 `karaoke_glide`，二次段每段取 4 點、直線段取端點；減少動態時在每個字起點跳一階）逐點換成關鍵影格，並在 x 跨過該列夾限邊界 rowStart − e 與 rowStart + rowW + e 處補一個關鍵影格，否則夾限的折點會被線性內插抹掉（拉寬是仿射對應，點與點之間的線性內插不受影響）。第一列在第一個字開始時 q＝−e（整列沒有主色）、最後一列在結束時 q＝rowW＋e（整列主色），中間各列照夾限接續。窗寬＝列寬＋2e＋外擴量（`KARAOKE_WINDOW_PAD_EM`＝0.5 em，容納超出列框的筆畫），相鄰列以兩列中線為界；整組以 `overflow: clip` 加同值的 `overflow-clip-margin` 裁切，窗移出行外時不會產生可捲動範圍。
  - 外觀與原本相同的兩個必要條件（臨時預覽量測的結論）：副本必須保留逐字 `span` 結構（副本是該行 span 的複製），改成一段純文字字距會差零點幾個像素；副本必須用原本的畫法（`color: transparent` 加上裁成字形的純色背景，`background-clip: text`、`box-decoration-break: slice`，`.lyric-karaoke-copy`），改用一般文字填色字緣的抗鋸齒不同。陰影底層副本 `.lyric-primary-shadow` 也照這兩點（原本是純文字加一般填色，字緣有細微差異）。
  - 時間：delay＝第一個字起點−目前位置（可為負），duration＝到最後一個字結束；播放時鐘平滑校正期間改以時鐘的時間軸換算（`playbackClockTimeline`，在時鐘變速處加關鍵影格），新的校正只就地重排動畫，掃光任何時刻都等於時鐘推算值；播放中的動畫起點固定在取位置的那一刻（`anchorAnimation` 設 `startTime`，不等第一個畫面提交，ADR 0028）。第一個字開始前顯示該行原本的文字（整行文字色、沒有主色）；從第一個字起點起，以兩個同時間的不透明度動畫（fill `forwards`，數值固定，只在起點跳一階）把原本的文字隱藏、圖層顯示（此時柔邊中心在行左緣 − e，畫面與切換前相同）；結束後柔邊中心停在行右緣 ＋ e，整行主色直到換行。暫停時所有動畫 `pause()`。跳轉、暫停、偏移改變時整行重建並從曲線上的位置接著走；行的方框或換行位置改變時（`ResizeObserver`，列矩形沒變就不重建）以原動畫的 `currentTime` 重建。其餘時間每幀不寫樣式、不量測版面，沒有計時器或逐幀回呼。
  - 文字陰影：窗會切掉 `text-shadow`，所以行本身帶 `text-shadow` 時（陰影模式的羅馬音）在窗下面多放一份只畫陰影的靜態副本（`.lyric-karaoke-under`，透明文字），窗內副本 `text-shadow: none`。原文在陰影模式的陰影見下一項。
  - 結果（臨時預覽，NX809J）：繪製程序 CPU 約 32%、GPU 執行緒 CPU 約 1–2%；暫停在同一幀與原本逐像素比較最大差 9/255。
  - 移除：`@property --lyric-line-fill`、`@keyframes lyric-line-wipe`、漸層背景、`LYRIC_LINE_ANIMATION`、`animation-play-state` 規則。
  - 待實機驗收：正式實作的外觀與 CPU（上列數字來自臨時預覽）、多列換行與行切換瞬間、描邊模式（夾限在 ±e，超出列框的描邊外緣在未唱到／已唱完的列端會略淡）、陰影模式羅馬音的陰影（原本 `text-shadow` 畫在裁成字形的背景之上，現在在文字之下）、減少動態。
- 陰影模式下逐字行的陰影（修訂，使用者核准）：
  - 問題（當時該行文字每一幀重畫）：陰影原本是行（`p.lyric-primary`）自己的兩道 `drop-shadow()`，文字每重畫一次，兩道模糊就重算一次（120 Hz 即每秒 120 次）。NX809J 實測 GPU 使用率約 67%、App 的 GPU 執行緒 CPU 約 48%。現在文字不再重畫，但行內有合成器動畫，filter 留在行上仍會每幀重算，所以做法不變。
  - 做法：該行包在 `.lyric-primary-stack`（`display: grid`，兩個子元素都在第 1 格，所以方框、換行與裁切完全相同，不用 JS 定位或計時器；容器取代原本 `p` 在 `.lyric-line` 的位置，沒有自己的內外距）。陰影模式時先放一份 `aria-hidden` 的副本 `.lyric-primary-shadow`（與該行相同的逐字 `span`、相同的裁字形背景畫法，類別與字型樣式同 `.lyric-primary`），以行內 `filter: url(#…)` 套 SVG 濾鏡；上面的動畫行 `filter: none`。帶 filter 的元素會與堆疊層一起畫、蓋在一般文字上面，所以動畫行必須自成堆疊層（`.has-words` 的 `isolation: isolate`）並排在副本之後才能壓在陰影之上（`tests/lyrics-shadow-geometry.test.mjs` 鎖定）。其他文字效果不產生副本與濾鏡。
  - 不透明度：`--lyric-text-opacity` 與其 transition 改套在容器上，兩個子元素固定為 1；否則半透明時文字會透出底下的陰影，與原本「整組一起半透明」不同。
  - 濾鏡等同原本兩道 drop-shadow 去掉來源文字：`a1 = blur(SourceAlpha, σ1)`、`s1 = flood(0.6) in a1`、`t1 = merge(s1, SourceGraphic)`、`b2 = blur(t1, σ2)`、`s2 = flood(0.38) in b2`、輸出 `merge(s2, s1)`；`color-interpolation-filters="sRGB"`，顏色是 `flood-color: rgb(var(--text-inverse-rgb))`，範圍 `x=-20% y=-300% width=140% height=700%`。Chromium 的 `drop-shadow()` 模糊值換成標準差是除以 2（3 px → 1.5、8 px → 4；Windows 截圖逐像素比對最大差 4/255）。兩個半徑只有一個來源：`lyrics-window.js` 的 `LYRIC_SHADOW_BLUR_PX`、`LYRIC_GLOW_BLUR_PX`（`DROP_SHADOW_BLUR_TO_SIGMA`＝0.5），`LyricsView` 用它們寫出 `--lyric-shadow-blur`／`--lyric-glow-blur` 與濾鏡的 `stdDeviation`，列內距 `LYRICS_ROW_VERTICAL_PADDING_PX` 也由它算出。濾鏡 id 用 `$props.id()`，每個 `LyricsView` 實例一個。
  - 結果（臨時預覽，NX809J，當時的漸層畫法）：GPU 使用率約 36%、GPU 執行緒 CPU 約 12%。Windows 與 Android 同一份程式，沒有平台分支或功能偵測後備。
  - 沒有採用：把陰影留在行上並只把 span 提升為合成層（filter 仍隨內容重算）；絕對定位加計時器同步副本（預覽手法，需要 JS 量測）。
- 譯文行永遠沒有逐字效果；羅馬音行只有在該行帶 `romanization_words`（DTO `romanizationWords`）時才有，規則與原文相同。
- 播放頁顯示順序為 原文 → 羅馬音 → 譯文。
- 只在換行、跳轉（時鐘 `jumpId`）、播放／暫停、偏移改變時重新計算並重建該行（含圖層）。
- 使用者偏移與行相同；逐字不套用 200 ms 換行提前（提前只作用於行，ADR 0029）。
- 純函式在 `src/lib/lyrics-word-highlight.js`，測試在 `tests/lyrics-word-highlight.test.mjs`。
- 工作列、浮動歌詞與 Android 讀同一份行資料（含 `endMs`），規則見 D10。

### D9 額外行的內容分類

LRC 同時間戳的行、SRT 多行 cue 與成對 cue、ASS 同時間不同 Style 的事件，第一行（檔案順序）是原文，其餘是額外行，依內容分成譯文或羅馬音（`crates/player-core/src/lyric_roles.rs`）。網易、QQ 另外帶來的譯文與羅馬音有明確標籤，不經這裡。

1. ASS 的 Style 名稱明確時優先（不分大小寫）：含 `roma`、`ローマ字`、`羅馬`、`罗马` 為羅馬音；含 `trans`、`中文`、`翻譯`、`翻译`、`譯文`、`译文` 為譯文。
2. 原文含漢字、假名或諺文，且額外行幾乎全是拉丁字（字母含長音與聲調符號、組合附加符號、空白、撇號、連字號、數字、基本標點）：羅馬音（拼音也算）；但其中出現兩個以上不同的英文功能詞（the、you、and、my、is…，刻意排除 to、me、in、no 等羅馬字也會用的詞）時是英文譯文。
3. 原文含漢字、假名或諺文，額外行也含：譯文。
4. 原文是拉丁字：額外行是譯文。
5. 內容無法判斷（只有標點、數字，或原文沒有文字）：沿用舊的位置規則（第一個額外行譯文、第二個羅馬音）；已被佔用時改放另一個空位。已有的角色保留，多出的行捨棄。
6. SRT 單一 cue 的多行，同文字系統的行是換行而非譯文；只有文字系統明顯不同（拉丁對亞洲字、亞洲字對拉丁、日文下沒有假名的漢字、韓文下沒有諺文的漢字）時，才從那一行起當額外行（`contrast_role`）。

增強型 LRC 寫入維持檔案順序（原文、譯文、羅馬音），讀回時依內容分類，結果相同。

## 第 5 節　研究：漸層字與原生逐字

### 5.1 播放頁的漸層掃色（CSS）

| 做法 | 能否純 CSS 動畫加 delay | CJK／換行 | 陰影／描邊 | 每幀成本 |
|---|---|---|---|---|
| `background-clip:text`＋`@property --p` 動畫漸層位置 | 可以 | 單一 span 的漸層以 inline box 計算，跨行斷開時每個片段各自從 0 開始，需改用 `box-decoration-break: clone` 且仍不連續 | 文字變成透明填色，`text-shadow` 會畫在文字下方而透出；描邊（`-webkit-text-stroke`）與背景裁切可並存 | 動畫期間該 span 每幀重繪（主執行緒 paint＋raster），一次一個字，面積小 |
| 亮色疊層＋`mask-image` 漸層位移 | 可以（`mask-position` 動畫） | 疊層須與底層同排版：重複一份文字並絕對定位，換行時兩份須完全一致 | 疊層與底層各自帶效果，陰影會疊兩次 | mask 動畫在 Chromium 多半走 paint，不在合成器上 |
| `clip-path: inset()` 動畫＋柔邊 | 可以，而且 `clip-path` 動畫可在合成器上執行 | 只能是矩形，跨行的字無法正確裁切 | `clip-path` 沒有柔邊，柔邊要再疊 mask，又回到 paint | 硬邊可在合成器上跑，近乎 0；柔邊則同 mask |

已採用第一列（見 D8）。陰影維持行上的 drop-shadow，span 不帶陰影。

量測（Chromium 測試頁：Edge 156、120 Hz、一行 24 個 CJK 字、34 px、行上兩層 drop-shadow，每字 350 ms 連續播放，每種模式 8 秒、三輪取一致值）：

| 指標 | 舊：逐字換色 | 漸層掃色 |
|---|---|---|
| 幀間隔 p50／p95 | 8.3／8.4 ms | 8.3／8.5 ms |
| 每幀 Paint 次數 | 0.05 | 1.8 |
| 每幀 Paint 時間 | 0.002 ms | 0.09 ms |
| 每幀 Raster 時間 | 0.004 ms | 0.10 ms |
| 每幀樣式重算 | 0.017 ms | 0.06 ms |
| 渲染主執行緒佔用 | 1.8% | 3.9% |

舊做法只在字的開始與結束各畫一次；掃色在唱中每幀重畫該字（含行上的 drop-shadow 區域），主執行緒多約 2 個百分點，沒有掉幀。Release 播放器（WebView2）未量測：量測當時播放器沒有開偵錯埠，依規則不重啟播放器；搭配連續歌詞視窗的實測仍待做。

### 5.2 Windows 原生與 Android 逐字

ADR 0034 的繪製器是 Windows.UI.Composition，以播放時鐘每幀提交，不使用合成器關鍵影格動畫。以下方案都依這個規則：每幀由播放時鐘算值，變化至少 1/8 裝置像素才提交。

**方案 A：每行一張亮色表面加移動裁切。**
- 每行已有的暗色表面外，再點陣化一張主色版本，疊在暗色表面上方。
- 每幀依音訊時鐘與各字 x 範圍（DirectWrite `HitTestTextRange`，載入時取得）算出裁切邊，變化 ≥ 1/8 裝置像素才 commit `InsetClip`，不用合成器關鍵影格。
- 只亮目前一個字時，裁切改成左右兩邊（目前字的 x 範圍）。
- 成本：記憶體加倍（每行兩張，共用快取也加倍）；每幀至多兩個值。陰影各自畫在兩張表面內；裁切邊會把陰影切成直線。

**方案 B：每字快取 sprite。**
- 每個字在載入時依整行版面點陣化白、主兩份，目前字只切 opacity；漸層時在主色 sprite 上放靜態漸層遮罩，每幀位移（≥ 1/8 px 才提交）。
- 數量：一行 10–30 字，每個視窗通常同時看得到 3–9 行，連續模式約 30–270 字 × 2 個 visual；記憶體約等於方案 A 再加每字邊距。
- 每幀 CPU：一個 opacity 或 offset；DWM：visual 多時合成成本上升。
- 缺點：
  - 陰影與描邊在字界要有邊距，否則相鄰 sprite 疊合時出現接縫或重複陰影；
  - 拉丁字母的字距與 kerning 要以整行版面的位置放置，不能各自排版；
  - 連續滑動與邊緣淡出套在父層，不受影響，但 visual 數目會讓共用快取的效益下降。

**方案 C：以字為節點的置中滑動加靜態置中遮罩（使用者提出）。**
- 連續滑動的節點從「行起點」改為「字起點」，讓正在唱的字恰好停在面板中心；曲線沿用單調 C1 與漂移修正。
- 不畫逐字、不需要主色副本，每行表面維持原狀；每幀仍只提交一個位移。
- 遮罩完全靜態，只在字級、面板尺寸、DPI 或設定改變時重建：
  - 中心 1 em（主行字級）為 100% 不透明；
  - 左右各 1 em 為「非目前歌詞透明度」（`inactiveOpacityPercent`，預設 50%）；這個寬度是主 session 的假設，待使用者確認；
  - 其外線性淡到面板兩端為 0。
- 頻帶交界建議做 0.1 em 的短柔邊，避免硬切在字形中間出現鋸齒。
- 每字調整漸層停駐點的設計已放棄：遮罩寬度不跟著目前字寬（CJK 一字與英文單字寬度差很多）。
- 譯文列建議用同一張遮罩，但以自己的字級換算 1 em，並跟著主列的位移（譯文同寬格，與現行連續模式一致）。

方案 C 的影響：
- 可讀性：之後的字在右側淡出，越遠越看不清；淡出寬度太窄會讀不到下一個詞。
- 速度變化：字密集或時間不均時滑動速度跳動大，需要限制最大速度與加速度（例如最大速度＝2 倍行平均速度），或對節點做移動平均。
- 沒有逐字的行退回行節點，與現在相同。
- 「文字排版」對齊設定在此模式下無意義（永遠置中），應停用或忽略。
- 工作列寬度窄時，1 em＋兩側 1 em 已佔不小比例，淡出區變短。

**Android**：每行快取 Bitmap，亮色以 `canvas.clipRect` 或平移的 `LinearGradient` shader 繪製；方案 C 的遮罩是一個 `LinearGradient`（同樣的頻帶），只在尺寸改變時重建。純函式與 Rust 共用 fixture。

**比較與建議**：
- 方案 C 每幀成本最低，也不增加記憶體，但改變閱讀方式；
- 方案 A 保留現有版面，成本是記憶體加倍；
- 方案 B 的 visual 數與接縫問題最多，不建議。

建議先決定是否要原生逐字變色。若只要「目前字在中心、兩側淡出」，採方案 C；若要逐字變色，採方案 A。

### 5.3 定案與實作（D10）

**連續模式：方案 C。**（Windows 原生工作列與浮動歌詞、Android 浮動歌詞）
- 行起點是硬節點：該行第一個字形的中心在行起點時剛好落在歌詞區中心（行級歌詞也一樣，`StripLayout.anchors`／Kotlin `firstGlyphCenters`，取代原本的左緣）。連續模式完全忽略個別字的時間（極短的字會讓捲動速度忽快忽慢）。每一行各自判斷有沒有逐字時間，不是整首歌切換模式（使用者核准）：有逐字時間的行只有兩個硬節點，行起點，與行結束（最後一個字的結束時間，該行最後一個字形的中心落在歌詞區中心）；所有行的節點依時間排序，用一條單調 C1 曲線串起來（`word_strip_knots`＋`knot_cubic`，切線為 Fritsch–Butland 加權調和平均，第一個與最後一個節點為 0，與行級的 `strip_cubic` 同一族），所以行內與「行結束到下一行起點」的空檔速度都平滑變化，沒有停停走走，也沒有 0.5–1.5 倍速度帶與字導引。沒有逐字時間的行除了起點，不是最後一行時還有自己的結束節點或長度上限節點（見下兩點）；單一字形的行（首尾字形中心相同）或結束不晚於起點的行沒有結束節點；從行結束到下一個起點節點的空檔速度（(下一行起點值 − 結束值) ÷ (下一行起點 − 結束時間)）大於該行自己的速度（(最後一個字形中心 − 第一個字形中心) ÷ (結束 − 起點)）時也不放結束節點，曲線從本行起點直接滑到下一行起點，相等時保留（各語言以交叉相乘比較，結果一致），最後一行（沒有下一行）保留結束節點；理由：最後一個字結束得太接近下一行時（例如 `[03:32.70]` 拿出下一颗软糖 結束於 215180、下一行起點 215190，20 px 字、40 px 行距），結束節點會讓捲動條在 10 ms 內移動 60 px（120 Hz 下單幀 16 px 再 44 px，前後約 1 px／幀），略過後整段約 0.6 px／幀；同一首歌另有 10 ms、30 ms 的空檔；重疊時（下一行起點不晚於本行結束）後一行的起點取代前面的節點，值維持非遞減。最後一行：有逐字時間時停在最後一個字的結束（不用估計）；沒有逐字時間時加上與行級相同的終點節點（`final_arrival_with_end_ms`：該行自己的結束時間，沒有時為行起點加下述末句終點估計，不超過曲目結尾；該行最後一個字形的中心），所以整首只有少數逐字行的歌，最後一行也照樣從第一個字形滑到最後一個字形，不會停在第一個字形（例：`[03:51.30]` 啦啦啦啦啦啦啦啦 沒有逐字、前面的 拿出下一颗软糖 有逐字，終點節點為 231300 → 235300）。`word_strip_knots(lines, final_arrival_ms)`／Kotlin `wordStripKnots(lines, finalArrivalMs)`；Android 的終點取決於曲目長度，所以 `StripModel.wordLines` 只存每行的節點輸入，`LyricsFramePlanner` 依（捲動條、終點）建一次節點，不在每幀建。整首都沒有逐字時間的歌也走同一條節點路徑（Windows `win.rs` 與 Android `LyricsRenderBuilder` 一律建節點輸入，`plan::StripInput.word_glide`／`StripModel.wordLines` 恆有值；`strip_cubic` 與 Kotlin `stripKnots` 只剩測試與備援）；沒有任何長度上限生效時（每行的下一行起點都不晚於起點＋上限），節點曲線與原本行級的 `strip_cubic` 逐係數相同（時間嚴格遞增時，Rust `without_word_times_the_knot_glide_is_the_line_glide`、Kotlin `theLineGlideIsTheRulesStripOffsetAtTheFractionalClock`）。沿用音訊時鐘的漂移修正（`plan::StripInput.word_glide` 為節點，下次重排在下一個節點）。
- 行自己的結束時間（使用者核准）：結束節點逐行決定，不看檔案格式、也不看整首有沒有結束時間：有逐字時間 → 最後一個字的結束；否則有自己的結束時間（D2 的 `endMs`，晚於起點）→ 該結束時間；否則 → 下述長度上限。最後一行：有逐字時間用最後一個字的結束；否則有自己的結束時間就用它（不超過曲目結尾），否則用末句終點估計。純函式 `knot_line_ends(起點, 文字, 最後一字結束, 自己的結束, 是否最後一行)` 回傳（結束, 上限），`final_arrival_with_end_ms`／`terminal_line_duration_ms` 算終點（Kotlin `WordLyricsRules.knotLineEnds`、`FloatingLyricsRules.terminalLineDurationMs`，共用向量 `knotLineEnds`、`finalArrivalWithEnd`）；結束節點的其他規則（空檔比本行快時略過、單一字形、結束不晚於起點、重疊時後者取代、值非遞減）照舊。例（共用向量 `stripGlide`）：SRT 般各行帶 cue 結束；cue 結束晚於下一行起點（下一行起點取代）；最後一行自己的結束超過曲目結尾（截在結尾）；同一首混合四種行：`啊啊` 1000→自己的結束 4000、`你好吗` 逐字（最後一字 11500，忽略自己的 13000）、`再见` 兩者皆無（上限 20000→22000）、`嗯嗯` 結束不晚於起點（上限 30000→32000）、最後一行 `晚安啦` 40000→自己的結束 46000。
- 行長度上限（使用者核准）：連續模式裡沒有逐字時間的行原本只有起點節點，長間奏前會把該行拖過整段空檔。現在不是最後一行、也沒有自己結束時間的這種行有長度上限 `line_cap_ms`（Kotlin `FloatingLyricsRules.lineCapMs`，存在 `KnotLine.cap_ms`／`capMs`）：與末句終點估計同一張 W／F 表與同一種字形叢集分段，寬叢集 1000 ms（`LINE_CAP_WIDE_GRAPHEME_MS`）、其他叢集（含空格）500 ms（`LINE_CAP_NARROW_GRAPHEME_MS`），空字串 500 ms。只有下一行起點晚於「起點＋上限」時才在該時間放結束節點（該行最後一個字形的中心落在歌詞區中心），否則行為不變；之後照結束節點的既有規則：結束節點到下一行起點的空檔用剩下的全部時間（同一條單調 C1 曲線），空檔比該行本身快時略過結束節點，單一字形的行沒有結束節點，重疊時後者取代、值非遞減。有逐字的行（用自己的最後一個字結束）、有自己結束時間的行（用該時間）、最後一行（自己的結束或末句終點估計 500／250 ms）與「無」模式不受上限影響。例：`[03:35.19]` 重新学会做梦和期望（9 個寬叢集，上限 9000 ms）後接 `[03:51.30]` 啦啦啦啦啦啦啦啦：結束節點在 224190 ms（03:44.19），剩下的 7.11 s 滑到 啦（共用向量 `stripGlide`，另有下一行在上限內、半形英文行 Hello world＝11×500＝5500 ms、整首純行級的例子；`lineCap` 向量）。
- 末句終點估計（使用者核准）：`terminal_line_estimate_ms`（Kotlin `FloatingLyricsRules.terminalLineEstimateMs`）逐個字形叢集相加（Rust `unicode-segmentation`、Kotlin `java.text.BreakIterator.getCharacterInstance`），每個叢集只看第一個碼位的 East Asian Width：W（Wide）或 F（Fullwidth）＝500 ms（`WIDE_GRAPHEME_MS`：漢字、假名、諺文、全形英數與標點、U+3000、寬 emoji），其他（A、N、Na、H：拉丁字母、半形空格、半形片假名、模稜兩可的標點）＝250 ms（`NARROW_GRAPHEME_MS`）；空字串算一個窄叢集 250 ms；仍不超過曲目結尾（`final_arrival_ms`）。取代原本的「每個字形 500 ms」，因為拉丁字母一個字形遠比一個漢字短。W／F 表只有一份：`scripts/generate-east-asian-width.mjs` 由 Unicode 17.0.0 `EastAsianWidth.txt`（另加檔頭註明的預設 W：未指派的 CJK 統一／相容表意文字區塊與第 2、3 平面）產生 Rust `crates/player-lyrics-rules/src/east_asian_width.rs` 與 Kotlin `EastAsianWidth.kt`，檔頭記版本與 SHA-256，`tests/east-asian-width.test.mjs` 檢查兩份相同；換 Unicode 版本時重跑該腳本。例：啦啦啦啦啦啦啦啦＝4000 ms；Hello world＝11×250＝2750 ms；愛してる love you＝4×500＋9×250＝4250 ms；ｱｲｳｴｵ＝1250 ms；ＡＢＣ！＝2000 ms；e＋U+0301＝250 ms（一個叢集）；か＋U+3099＝500 ms；❤️（U+2764 為 N，加 VS16 仍是 N）＝250 ms；國旗（區域指示符為 N）＝250 ms（共用向量 `finalArrival`）。平台差異：寬窄表兩方相同，只有分段器隨平台的 Unicode 版本（Android 系統 ICU、JVM 單元測試的 JDK、`unicode-segmentation`），最新的 emoji 序列或 Indic 子音連結（GB9c）在較舊的分段器可能切成不同數量的叢集；共用向量避開這些情況。
- 遮罩（實驗性，使用者核准；若不滿意可整筆還原提交 a457599；下列以「非目前歌詞透明度」a 為參數的描述已被 5.4 取代，現為主要／次要兩個值，`centre_mask_stops(W, em, main, secondary)`）：固定在歌詞區、不隨文字移動的靜態遮罩（`centre_mask_stops(W, em, a)`，Rust／Kotlin 共用向量 `centreMask`）。W＝歌詞區寬、e＝主行字級 1 em、a＝「非目前歌詞透明度」÷100：x 在 [0, e] 由 0 直線升到 a，[e, W/2 − e/2] 由 a 直線升到 1，中心 1 em 為 1，右側對稱。歌詞區窄於 4 em 時 e 改用 W/4，各段長度仍為正、往兩端單調遞減、不超過 1；a＝1 時中間全平，只剩兩端 1 em 淡出。取代先前的置中遮罩（中心 1 em 不透明、直線降到兩端 0、不套用非目前透明度）。
- 行級與逐字歌詞都用這張遮罩，取代邊緣淡出與行淡化：連續模式下沒有每行的非目前透明度權重與 200 ms 過渡，所有格的透明度係數為 1，透明度只由位置決定。
- 譯文列沒有自己的節點：它是同一條捲動條的格，跟著主列的位移，並用同一張遮罩（以主列的 em 計算）。
- 羅馬音列只有在 `romanizationWords` 存在時才有逐字效果；原生視窗目前不顯示羅馬音列。
- Windows 遮罩是 `CompositionLinearGradientBrush` 的停駐點（`Mask::Centre`，與邊緣淡出共用 `FadeHost`）；Android 是每列一個 `LinearGradient`，以 `saveLayer`＋`DST_IN` 套用（連續模式時關閉 `EdgeFadeLayout` 的邊緣淡出），只在寬度、字級或主要／次要透明度改變時重建；Windows 的 `FadeHost` 鍵也含這兩個值（5.4）。

**「無」模式：卡拉 OK（方案 A）。**
- 套用「文字排版」對齊。
- 已唱的部分用主題主色，還沒唱的用文字顏色；一整行只有一條邊界，沿一條平滑曲線（`karaoke_glide`）移動：第一個字起點時在第一個字的左緣、最後一個字結束時在最後一個字的右緣（整行亮）是硬節點，中間以每個字的起點（左緣）與結束（右緣）為軟導引，速度維持在整行平均掃描速度的 0.2–2 倍；開始前停在第一個字左緣，結束後整行主色。與播放頁共用同一條曲線（播放頁以字寬比例為座標）。同句內檔案沒有單獨標時間的空格（附在字前後的空白）不計時、不顯示動畫；檔案自己標了時間的空格（只有空白的字）照原始值當一般的字掃過其寬度：各平台算字範圍時去掉有字的字前後的空白，相鄰字範圍之間的空隙（空格）不佔時間，曲線把空隙當作不存在地跑完，邊界在到達前一字結束的瞬間直接跳過空隙（`expand_gaps`；Windows `trim_spaces`、Android `spans`、播放頁 `karaokeLine` 量測前後空白寬）。長字（`GLIDE_LONG_WORD_SPEED`）：字自己的速度（字寬÷字時間，空格不計）低於整行平均速度的 0.5 倍就是長字，它的起點（左緣）與結束（右緣）也成為硬節點，其餘的字仍是所在段內的軟導引；沒有長字的行就是原本的一段（只有行首與行尾兩個硬節點），行為完全不變。
- 柔邊（使用者核准；取代原本的硬邊）：邊界與播放頁相同，定義只有一份。`player-lyrics-rules`：`KARAOKE_EDGE_EM`＝0.15（播放頁 `--lyric-line-edge: 0.15em`，em 是該行字級），`karaoke_edge_half_width(字級 px)`＝半寬，`karaoke_accent_share(x, 邊界, 半寬)`＝主色比例 `clamp((邊界 + 半寬 − x) ÷ (2 × 半寬), 0, 1)`（半寬 0 時為硬邊），`karaoke_edge_at(曲線, 時間)`＝該時刻的邊界、第一個字開始前為「沒有邊界」，`karaoke_edge_centre(邊界, L, W, 半寬)`＝柔邊中心 `L − 半寬 + clamp((邊界 − L) ÷ W, 0, 1) × (W + 2 × 半寬)`（半寬為 0、W 不大於 0 或任一值不是有限數時直接回傳邊界），`karaoke_centre_at(曲線, 時間, 半寬)`＝以曲線自己的範圍（第一個值到靜止值）套用前者。Kotlin `WordLyricsRules` 有同名函式（`karaokeEdgeCentre`、`karaokeCentreAt`），播放頁 JS 為 `karaokeEdgeCentre`；共用向量 `karaokeEdgeHalfWidth`、`karaokeAccentShare`、`karaokeEdge`、`karaokeEdgeCentre`、`karaokeCentre`；`tests/lyrics-karaoke-edge.test.mjs` 檢查播放頁 CSS 的值與兩個漸層停駐點（主色在 fill − edge、文字色在 fill + edge）等於規則。
  - 兩端完全進出（使用者決定，播放頁、Windows、Android 同一規則）：第一個字開始前整行是文字色、完全沒有主色；曲線的邊界 E 從第一個字左緣 L 走到最後一個字右緣 L＋W，畫的是拉寬後的柔邊中心 E′＝`karaoke_edge_centre`(E, L, W, h)，所以第一個字開始時 E′＝L − h、整行主色比例全為 0（與開始前相同，不跳變），最後一個字結束時 E′＝L＋W＋h、整行 100% 主色並保持到換行。曲線的時間形狀與每個字的速度限制不變，只改輸出到柔邊中心的對應。暫停時停在當下的位置。原生端沒有「減少動態」的硬邊分支；播放頁減少動態時 h＝0，E′＝E。
  - 每個像素的結果必須是「主色圖 × m ＋ 文字色圖 ×（1 − m）」（m＝該像素的主色比例，兩張圖都是預乘 alpha）。兩個 sprite 用一般的疊加做不到：(1) 兩張各套互補的遮罩再疊，柔邊區的不透明度變成 1 − m(1 − m)α，中間只剩 0.75；(2) 文字色圖不裁、主色圖套遮罩疊在上面，凡是不完全不透明的像素（字緣抗鋸齒、陰影）都多出 m(1 − α) 的下層，已唱部分的陰影變深、字緣變粗。以 40 px 字實算，這兩種做法與公式的最大差距都是 64/255。另外兩張圖的 alpha 本來就不完全相同（DirectWrite 的字緣對比修正隨文字顏色而變，實測最大相差 27/255），所以也不能假設「兩張只差顏色」。
- Windows：每行快取文字色與主色兩張表面（版面相同，陰影／描邊的顏色都取自文字顏色）。逐字行只有**一個** sprite，筆刷是 `CompositionEffectBrush`（`crates/player-lyrics-native/src/karaoke_blend.rs`）：三個來源（兩張表面的 `CompositionSurfaceBrush`，與一支 alpha＝m 的白色 `CompositionLinearGradientBrush`，預乘後為 (m, m, m, m)），效果圖是三個 D2D 算術合成（`CLSID_D2D1ArithmeticComposite`，以 `IGraphicsEffect`＋`IGraphicsEffectD2D1Interop` 描述）：主色 × m、文字色 − 文字色 × m、兩者相加；中間值都在 0–1 內。這是真正的交叉淡化，所以整體不透明度不變、陰影只畫一次、字緣不會疊兩次。漸層筆刷用絕對座標，起點 −半寬、終點 +半寬、兩端夾住，每幀只寫它的 `Offset`（＝柔邊中心，`WordEdge`、`word_edge_at`＝`karaoke_centre_at`；可在表面外，筆刷兩端夾住），移動至少 1/8 裝置像素才提交，曲線靜止後（最後一個字結束起）一定寫入精確值；沒有邊界時位移放在表面左外側，整張比例為 0。效果工廠每個合成器只編譯一次（第一條逐字行出現時），每行換行時建立筆刷與一個 sprite，不在每幀建立資源或點陣化；裝置重建時隨 `Gfx` 重建。下一行的主色副本會預先點陣化。主色由主視窗以 `lyrics-accent-color` 廣播。
  - 量測（`karaoke_probe.rs`，`cargo test -p player-lyrics-native karaoke_soft_edge -- --ignored --nocapture`；不建立視窗，以 Windows.Graphics.Capture 從 visual 讀回合成結果）：40 px 字，陰影／描邊／無效果三種，邊界在「沒有邊界、行首 − 半寬（第一個字開始時的靜止位置）、行首、非整數位置、中央、行尾、行尾 ＋ 半寬（結束後的靜止位置）」七處，sprite 在整數像素與 0.375 px 位移兩種位置，並在實際使用的邊緣淡出容器（`CompositionVisualSurface`＋遮罩筆刷）內再量一次：與公式的最大差距 1/255（8 位元捨入）。CPU／GPU 成本與實機外觀尚未量測。
- Android：主色副本是另一組紋理（`TexKey.accent`），文字著色器（`GlLyricsRenderer`）對兩張紋理取樣後以 `mix(文字色, 主色, clamp((uEdge + uEdgeHalf − x) ÷ (2 × uEdgeHalf), 0, 1))` 混合（兩張都是預乘 alpha，就是上面的公式），`uEdgeHalf`＝`RenderLook.karaokeEdgeHalfPx`（實體像素）；每幀只更新 uniform，不重新點陣化。`FrameParams.karaokeX`＝文字位置＋`karaokeCentreAt`（柔邊中心，可在行外；行外部分沒有紋理，不影響繪製）；第一個字開始前為 NaN，整行以文字色紋理繪製。邊界移動時以 1/8 px 量化、靜止時取整數像素；在兩端（第一個字開始時與最後一個字結束起）以文字實際繪製的位置為準往行外取整（`quantiseOut`），取整不會讓柔邊回到行內。主色經 `floatingLyricsUpdate { accentColor }` 送達；行資料帶 `words`（`{s, e, t}`）、`lead`（前導空白的 UTF-16 長度）與 `endMs`（行自己的結束；Windows 經 `taskbar-lyrics-data` 的 `endMs` 進 `player-lyrics-native` 的 `LyricLine.end_ms`）；偏移與起點、逐字一樣套用在播放時鐘上，所以結束時間與起點同一時間基準。
- 每一行各自判斷：自己帶逐字時間的行掃色；沒有逐字但有自己結束時間的行視為一個從行起點到行結束、涵蓋整行的字，同樣以 `karaoke_glide` 掃色（使用者核准，`whole_line_word`／Kotlin `WordLyricsRules.wholeLineWord`，共用向量 `wholeLineWord` 與 `karaokeGlide` 的單字例；曲線每行建一次）；兩者皆無的行照一般行顯示（Windows `LyricLine::karaoke_words()`、Android 每行的 `karaoke`、播放頁 `karaokeWordsOf`＋`karaokeLineAnimation` 都以行為單位）。
- 譯文列不變色；長句橫向捲動照常（邊界以該行影像自己的座標計算，跟著捲動位移）。

**量測**（`--example demo`，3 個視窗：1 個浮動、2 個工作列樣式，都在 120 Hz 主螢幕（3840×2160）；release 建置，每段 32 秒、取中間 20 秒；`MOE_DEMO_WORDS=1` 為每行 80% 逐字）：

| 情境 | 本程序 CPU | 點陣快取（20 秒後） | 每視窗提交 | 超過 1.5 幀的取樣間隔（每視窗） |
|---|---|---|---|---|
| 無，行級 | 0.70% | 12.2 MiB | 只有長句捲動 | 6 |
| 無，卡拉 OK | 1.56% | 23.0 MiB | 唱字時約每幀 1 次（約 95/s） | 6 |
| 連續，行級 | 1.40% | — | 每幀 | 4–6 |
| 連續，逐字（方案 C） | 3.12% | — | 每幀 | 7–9 |

- （本表與下列數字量於當時的設計；之後連續逐字的曲線改為每行兩個節點、遮罩改為主要／次要兩個值〔5.4〕，這些數字沒有重測。）
- 卡拉 OK 的點陣快取約加倍（每行兩張）；本程序 CPU 增加約 0.9 個百分點，來自唱字期間每幀的裁切提交。換字時沒有額外掉幀：唱字期間邊界連續移動，換字不會讓取樣間隔變長。
- dwm 的 CPU 量不到：一般權限讀不到 dwm 的處理器時間。只在 120 Hz 主螢幕量過；60 Hz 虛擬螢幕沒有量。
- 連續模式加卡拉 OK（方案 C＋A）的估計：看得到的每行都要主色副本，點陣快取約加倍（每視窗再加約 10 MiB）；位移本來就每幀提交，正在唱的那格多一個裁切值，CPU 估計再增加不到 1 個百分點。尚未實作，由使用者決定。

**平滑曲線**（`crates/player-lyrics-rules/src/glide.rs` 的 `smooth_glide`，現在只用於卡拉 OK 邊界，是參考實作；播放頁 JS `src/lib/lyrics-glide.js`、Kotlin `WordLyricsRules.smoothGlide` 以共用向量 `glide`／`karaokeGlide` 比對；連續模式的節點曲線向量為 `stripGlide`）：
- 輸入是硬節點 `(t, v)`（時間嚴格遞增，同時或更早的後者丟掉，值非遞減）、每段之間的軟導引，以及兩端是否緩起緩停（捲動條：兩端速度 0，條在曲線外靜止；卡拉 OK：兩端用該段平均速度）。
- 每段平均速度 a，速度帶 [0.2a, 2a]（`GLIDE_MIN_SPEED`／`GLIDE_MAX_SPEED`）。每個硬節點有切線 m：兩鄰段的調和平均夾進兩段速度帶的交集；兩段相差超過 10 倍（2 ÷ 0.2）、交集為空時取較慢段的上限 2·min。硬節點兩側各有一段斜率 m 的直線，長度為較短鄰段的 1/8（`GLIDE_KNOT_WINDOW`）。
- 折線：從硬節點窗口的端點出發，每個導引的值夾進「從前一點以速度帶能到達」與「還能以速度帶到達段尾窗口」兩個範圍的交集（必不為空），所以每一小段斜率都在速度帶內，且單調。
- 除硬節點外每個轉角以對稱二次曲線圓角，半徑為兩鄰小段較短者的一半：速度在兩斜率間線性變化，不離開速度帶、連續（C1）；硬節點不圓角，值剛好命中。導引點會被圓角偏離最多 r·Δs/4。
- 輸出為分段多項式 `GlidePiece { t, v, s, c }`（值 `v + s·u + c·u²`），`glide_at` 給值、速度與半加速度；Windows 計畫把每段轉成 `AddCubic` 鍵（c3＝0），重排在 `next_glide_break`（已被取代：Windows 不再使用合成器動畫，而是每幀依音訊時鐘在曲線上取樣並只提交有變的值，ADR 0034）；Android 每幀讀 `glideValue`。
- 例外（測試明列）：緩起緩停的兩端窗口內速度從 0 升到帶內；相鄰兩段平均速度差超過 3 倍時，交界窗口（約 1.5 個窗口長）內較快那段低於 0.5 倍。
- 測試：Rust `glide::tests`（120 Hz 取樣：單調、C0／C1、硬節點、速度帶；密集字、長間奏、同時節點）、`tests/lyrics-rules-vectors.test.mjs`、`LyricsRulesVectorsTest`。

- 時鐘（兩平台與播放頁同一條規則）：連續條位移、逐字邊界與「無」模式的選句與捲動，都由同一個播放時鐘算出（`player_output_rules::clock`，Kotlin 鏡像 `PlaybackClockRules`，ADR 0028）：只有手動跳轉、換曲或偏差超過一秒才跳，其餘只變速、不停不退；暫停停在顯示位置。Windows 每次重排把變速的結束點當成計畫節點，Android 每幀直接取時鐘的估計值。

### 待使用者決定

- 連續模式是否也加卡拉 OK 變色（方案 C＋A，成本見 5.3）：仍未決定，也未實作（卡拉 OK 只在動畫「無」）。
- 已決定並實作：歌曲資訊面板「導入使用中歌詞」遇到逐字歌詞時寫入增強型 LRC（`lyricsToText`；原先「只寫行級」的狀態已不適用）。增強型 LRC 的讀取也已實作（`parse_lrc`）。
- 尚未實作：WebVTT 檔案格式（SRT 解析器接受其 cue 版面）、TTML、SYLT。

## 測試

- `player-core`：
  - `lyric_formats` 單元測試：SRT、ASS、偵測、Unusable、旁檔排序；
  - `lyrics` 單元測試：yrc 逐字、空白、零長字、ytlrc 與 tlyric 合併、舊 JSON 相容、簡繁對齊；
  - 忽略測試 `tests/lyrics_samples.rs`：以 `MOE_LYRICS_SAMPLES` 讀網易回應，只檢查結構性質，樣本不提交。
- `player-core` `local_lyrics`：共用查找規則以假的檔案存取測試（兩平台都跑）：查找順序與種類開關、旁檔順位與壞檔略過、大小寫（分／不分大小寫的檔案系統結果相同、同名不同大小寫的順序）、列不出資料夾的退路、大小上限只在沒找到時回報、非 UTF-8、`content://` 只在沒有本機檔時讀、遠端順序與記下的檔案、連不上的伺服器只問一次且不影響本機檔、`std_files` 拒絕連結與資料夾外的檔案。
- `player-platform-windows`（Windows 檔案存取）：內嵌優先、旁檔排序、壞掉的內嵌字幕改用旁檔、遠端順序。
- `src-tauri`：
  - 服務層的內嵌字幕與 Unusable 改用旁檔；
  - yrc 取代 LRC；
  - 逐字旗標；
  - 「不再搜尋」：`a_cleared_track_shows_its_embedded_lyrics_without_searching_online`、`a_cleared_track_shows_its_sidecar`、`a_cleared_track_without_local_lyrics_is_not_searched_until_the_user_searches`（經 `search_loaded_track`，以固定傳輸檢查沒有任何線上請求；手動搜尋與選擇仍可用），JS `tests/lyrics-controller.test.mjs`。
- 行結束時間：`player-core` 的 `every_format_reads_its_line_end`、`merged_extra_rows_keep_the_main_line_end`；`player-lyrics-rules` 的 `a_line_without_word_times_ends_at_its_own_end_time`；`player-lyrics-native` 的 `a_line_with_its_own_end_is_swept_as_one_word_and_word_timed_lines_are_unchanged`；`src-tauri` `native_lyrics` 的 `lyrics_data_carries_each_lines_own_end`；Kotlin `aLineWithItsOwnEndEndsThereInsteadOfAtItsCap`、`aLineWithItsOwnEndAndNoWordTimesIsSweptAsOneWord`；JS `tests/lyrics-word-highlight.test.mjs`（起訖行掃色、沒有結束不掃、逐字行不變）、`tests/lyrics-import.test.mjs`、`tests/taskbar-lyrics-data.test.mjs`、`tests/floating-lyrics-settings.test.mjs`。
- 原生與 Android 規則：`crates/player-lyrics-rules` 的 `words.rs`／`glide.rs` 單元測試（含 `a_line_without_word_times_ends_at_its_cap_before_a_long_interlude`）與共用向量（`stripGlide`、`lineCap`、`knotLineEnds`、`finalArrivalWithEnd`、`wholeLineWord`、`karaokeGlide`、`glide`、`centreMask`、`sung`；由 Rust `cargo run -p player-lyrics-rules --example generate_vectors` 產生，`shared_vectors.rs` 檢查提交的檔案與產生器輸出逐位元相同），JS `tests/lyrics-rules-vectors.test.mjs`（只比對播放頁仍在執行的 JS：選句、偏移、捲動與卡拉 OK 曲線）、Kotlin `LyricsRulesVectorsTest`；三邊都有卡拉 OK 邊界的逐幀連續性測試；`player-lyrics-native` 的 `plan.rs` 測試逐字計畫（`word_timed_plans_follow_the_glide_and_keep_every_cell_whole`：節點曲線、譯文跟著同一位移、沒有行淡化；`a_last_line_without_words_glides_to_the_terminal_knot_in_a_word_timed_song`）；共用向量 `stripGlide` 每例帶 `finalArrivalMs`，每行帶 `capMs`（含上述歌曲、終點被曲目結尾截斷、逐字最後一行忽略估計、純行級、長度上限的各例）；Kotlin `aLastLineWithoutWordTimesGlidesToItsLastGlyphInAWordTimedSong`、`aLineWithoutWordTimesEndsAtItsCapBeforeALongInterludeInALineTimedSong`。
- 前端：`tests/lyrics-word-highlight.test.mjs` 檢查時間計算、簡繁、掃色 keyframes 與 `@property`、沒有 fill／filter、減少動態時改用換色、羅馬音逐字與顯示順序。
- `player-core` 的 `lyric_roles` 測試：日文＋羅馬字＋中文兩種順序、長音、韓文＋羅馬字＋英文、英文原文＋中文、中文＋拼音（含組合聲調）、Style 提示、無法判斷時的位置規則；`lyric_formats` 與 `lyrics` 另測 SRT 多行與成對 cue、ASS Style、LRC 兩種順序與寫入格式讀回。

## 參考資料

- ASS 覆寫標籤（`\k` 系列）：https://aegisub.org/docs/latest/ass_tags/
- SubRip：https://en.wikipedia.org/wiki/SubRip
- WebVTT：https://www.w3.org/TR/webvtt1/
- 網易 yrc、QQ qrc：沒有官方規格，依實際回應整理。

### 5.4 修訂：主要／次要透明度取代視窗透明度與共用的非目前透明度（使用者核准）

- 設定：播放頁（`lyricsPreferences`）、工作列（`taskbarLyrics`）、浮動（`floatingLyrics`）各自儲存 `mainOpacityPercent`（1–100，預設 100）與 `secondaryOpacityPercent`（1–100，預設 50）。數值是絕對百分比，互不夾限（次要可大於主要），介面不灰化任何一個。舊鍵 `opacityPercent`（工作列、浮動）與 `inactiveOpacityPercent`（共用）不遷移，載入時忽略；缺少新欄位時取預設。「外觀」群組改名「文字效果」（群組內的選擇器不再顯示同名小標，只留 aria-label），分頁「一般」改名「播放頁」。
- 播放頁：目前行 `mainOpacityPercent`，其餘行 `secondaryOpacityPercent`（`getLyricLineOpacity`）；沒有目前行時（尚未到第一句）全部以主要透明度顯示；換行的 CSS 淡化過渡不變。
- 視窗，動畫「無」：顯示中的那一行以主要透明度繪製，次要透明度無作用（滑桿照常可用）。動畫「連續」：遮罩 `centre_mask_stops(W, em, main, secondary)`：0 → 次要（兩端 1 em）→ 主要（到中心 1 em 的平台），Rust／JS／Kotlin 共用向量 `centreMask`（含次要大於主要、主要很小、窄寬度）；所有格與容器的不透明度為 1。
- 資料流：移除 `lyrics-inactive-opacity` 廣播與 Android `floatingLyricsUpdate` 的獨立 `inactiveOpacityPercent`；兩個值跟著各視窗自己的設定進入 Windows 的 `Look`（`main_opacity_percent`／`secondary_opacity_percent`）與 Android 的 settings。`lyricsLineOpacityFactor`／`line_opacity_factor` 與 Kotlin 的 `inactiveFactor`／`cellOpacity` 已無用途而移除。
- Android：浮動視窗的視窗 alpha 恆為 1；鎖定（`FLAG_NOT_TOUCHABLE`）且 Android 12+ 時為 min(1, `maximumObscuringOpacityForTouch`)，繪製值不補償，所以鎖定時整體亮度被系統上限（通常 0.8）壓住，這是刻意的取捨。動畫「無」時兩個列視圖以主要透明度作為自己的 alpha（背景與鎖頭不受影響）。

### 5.5 修訂：每個歌詞分頁各自的字體粗細（使用者核准）

- 設定：播放頁（`lyricsPreferences`）、工作列（`taskbarLyrics`）、浮動（`floatingLyrics`）各自儲存 `fontWeight`（整數，100–1000，滑桿步進 100，預設 500）。缺欄位取 500，載入時夾在範圍內（Rust `LYRICS_FONT_WEIGHT_RANGE`／`default_lyrics_font_weight`，JS `LYRICS_FONT_WEIGHT`／`normalizeLyricsFontWeight`，Kotlin `FloatingLyricsRules.fontWeight`），不遷移。滑桿「字體粗細」在「字體與大小」群組、緊接「譯文大小（相對原文）」之後，三個分頁與播放頁快速設定共用 `LyricsLookSettings.svelte`。
- 意義：`fontWeight` 是原文的字重；譯文與羅馬拼音恆為 `fontWeight − 50`（`lyricsAuxiliaryWeight`／`translation_weight`／`auxiliaryFontWeight`，至少 1，所以字重 100 時為 50）。
- 播放頁：`LyricsView.svelte` 以 CSS 變數 `--lyric-primary-weight`／`--lyric-auxiliary-weight` 取代寫死的字重（原文 500；譯文與羅馬拼音原本沿用預設字重）；行內墨水行高以同一字重量測（canvas 字型字串帶字重），字重改變時重測；列高仍由 DOM 觀察器量測，所以版面會跟著重排。
- Windows 原生：`Look.font_weight`；DirectWrite 的 `DWRITE_FONT_WEIGHT` 只收 1..=999，設定值 1000 以 999 繪製（`dwrite_weight`）。點陣列改為 `(文字, 字級 px, 字重)`，主列用 `fontWeight`、譯文列用 −50，所以點陣鍵（`plan::raster_key`）含每一列的字重：字重不同的視窗不共用點陣。字重會改變文字寬度、第一與最後字形中心，所以連續模式的行寬量測鍵（`Win.measured`）含字重；設定改變時整份快取與量測清除並重新規劃（`Cmd::Look`），不是每幀。卡拉 OK 的白色與主色兩張表面用同一字重。行框以 Segoe UI Medium 的 ascent／descent 計算，沒有隨字重改變（同一字型家族各字重的垂直度量相同）。
- Android：`LyricLineView.setLook` 帶字重，API 28 以上 `Typeface.create(Typeface.DEFAULT, weight, false)`；minSdk 24，更舊的系統只有一般與粗體，字重 ≥ 600 用粗體、否則一般（`FloatingLyricsRules.typefaceChoice`）。`LineLook`（`LineRasterCache` 的鍵）含字重，改變時所有行重新點陣化並重新量測；`stripFor` 的鍵含字重。字重隨 `floatingLyricsUpdate` 的 settings 傳入，不需新通道。
- 非可變字型（Segoe UI、Roboto 等系統字型視版本）無法呈現所有字重，系統會對應到最近的可用字重，不特別處理。

### 5.6 線上歌詞自動套用的門檻（現行規則，自 AGENTS.md 移入）

- `player-core` 的 `auto_lyric_candidate`：在依分數排序的候選中，取第一個同步歌詞且通過 `passes_auto_match_gates` 的候選。門檻兩者都要過：標題正規化相似度 ≥ 0.88（`AUTO_MATCH_TITLE_MIN_SIMILARITY`），時長差 ≤ 2 秒（`AUTO_MATCH_MAX_DURATION_DIFF_MS`，任一方未知即不合格）。
- 分數（`score_lyric_candidate`，夾在 0..1）只用於排序、不決定是否採用：標題 0.55、演出者 0.25、時長 0.15、專輯 0.05，缺欄位的項目不加分。D6 的逐字候選同分時排在行級候選之前，所以門檻不變。
- 手動選擇永遠優先於自動套用。

### D11 hanser歌詞庫：使用者自己的線上歌詞來源（2026-11-04，使用者核准）

來源是使用者自己的 GitHub 倉庫 `XPRAMT/hanser-lyrics`（分支 `main`），內含人工校正的逐字 LRC，放在 `lyrics/`，檔名 `<演出者> - <曲名>.lrc`（UTF-8 含 BOM；每行 `[行起點]<行起點>文字<行結束>`，同一檔可含譯文行，同時間戳的額外行依 D9 分成譯文／羅馬音）。倉庫會成長，所以 App 靠根目錄的清單檔 `index.json` 找歌，不掃描檔名。實作：`src-tauri/src/hanser_lyrics.rs`（`LyricProvider::HanserLyrics`，序列化 `hanserlyrics`；介面標籤＝清單的 `name`，缺少時為倉庫名 `hanser-lyrics`，見下）。

- 清單（版本 1）：`{ "version": 1, "songs": [ { "title", "artists": [..], "album", "durationMs", "file" } ] }`。`title`（非空字串）、`artists`（非空字串陣列）、`file` 必填；`album`、`durationMs` 可省略或 null。`file` 必須以 `lyrics/` 開頭、不含 `..`／`.`／空區段、`:`（協定）、反斜線、控制字元，且 ≤ 128 位元組；任一欄位違規的條目略過、其餘保留。清單不是 JSON、版本不是 1、沒有 `songs` 陣列、超過 1 MiB（`MAX_MANIFEST_BYTES`）、404 或網路失敗，一律視為「沒有候選」，不顯示錯誤（也不讓搜尋失敗），本機歌詞與播放不受影響。
- 網址：清單 `https://raw.githubusercontent.com/XPRAMT/hanser-lyrics/main/index.json`，歌詞檔＝同一基底加上逐區段百分比編碼的 `file`（空白與中日文都編碼，`/` 保留）。請求與其他來源相同：`LyricsProviderClient::request_limited`（5 秒逾時、取消權杖、大小上限、`HttpTransport` 可注入），歌詞檔上限 512 KiB。線上來源各有開關，另有總開關「線上搜尋」。所有搜尋開關（線上總開關、四個來源、本機旁檔）只管「自動」行為（播放時查詢、`lyrics_get_track`、`lyrics_search` 的自動模式）；手動動作（`lyrics_search` 帶 `manual: true`，即歌詞選擇器開啟、按搜尋或重試）一律不看開關，查所有線上來源、列所有本機種類、AMLL 升級照常，不特例：`search_loaded_track` 在手動時把開關換成全開。設定 `lyricsSearch`＝`{enabled, netease, qqmusic, hanserLyrics, amllQrc}`（設定 → 歌詞 → 搜尋分頁，預設全開；`enabled` 關閉時完全不發網路請求、走一般的「沒有候選」，四個來源旗標保留原值不動，總開關重新打開即恢復；命令 `settings_get_lyrics_search`／`settings_set_lyrics_search`）。自動搜尋當下讀目前設定，只查開著的來源（`load_search_page` 的 `enabled` 參數），總開關關閉或來源全關就不發任何請求、走一般的「沒有候選」；AMLL QRC 升級依附 QQ 命中，要 `enabled`、`qqmusic` 與 `amllQrc` 都開才會執行。同曲目的自動搜尋共用 flight 以「曲目＋線上開關組合＋本機種類」為鍵，不同組合不互相共用；換頁載入更多沿用該次搜尋開始時的組合（手動搜尋即全開）。關掉來源不刪除、不重搜已套用的歌詞，本機（內嵌／旁檔）歌詞不受影響。
- 快取：解析後的清單存在 `LyricsProviderClient` 的行程內快取（`ManifestCache`）10 分鐘（`DEFAULT_MANIFEST_TTL`）；過期後帶 `If-None-Match`（上次的 ETag）重問，304 沿用舊清單；同時只會有一個清單請求，其餘搜尋等同一個答案。失敗後 60 秒內（`MANIFEST_FAILURE_RETRY`）不再重問；刷新失敗保留舊歌（404 才清空）。不在非同步執行緒外呼叫網路，也不在資料庫鎖內。
- 比對：標題用既有的正規化（NFKC、小寫、簡繁折疊，`title_similarity`）相似度 ≥ `AUTO_MATCH_TITLE_MIN_SIMILARITY`（0.88，同其他來源）就是候選；沒有演出者條件，清單的演出者以 `A / B` 帶在候選上，只影響共用分數（`score_lyric_candidate` 的演出者權重），與網易雲、QQ 音樂相同。曲目沒有標題就沒有候選。清單有 `durationMs` 就當候選時長，否則候選時長未知。候選 id `hanserlyrics:<file>`；歌詞檔經 `parse_any_lyrics`（增強型 LRC，逐字加譯文）。
- 自動套用：沒有專屬規則，`HanserLyrics` 與其他來源走同一條 `passes_auto_match_gates`（標題相似度 ≥ 0.88、雙方時長都已知且差 ≤ 2 秒、同步歌詞）。理由：清單 `index.json` 現在為每首歌記錄 `durationMs`，不需要特殊閘門；`durationMs` 為 null 的歌不會自動套用，只在候選清單中供手動挑選。
- 優先序：同時有其他來源通過閘門時，`auto_lyric_candidate` 先取通過閘門的 `HanserLyrics`，沒有才照原順序；`rank_lyric_candidates` 讓 `HanserLyrics` 候選排在所有標題相似度不高於它的候選之前（其他排序不變）。
- 資料：沒有 schema 變更；自動套用的結果照既有規則寫入歌詞快取（provider 欄位是 JSON 內的 `hanserlyrics`），手動選擇照舊。授權：歌詞是使用者自己的倉庫，仍只在搜尋歌詞時連線，不內建、不在曲庫同步時抓取。
- 來源名稱（2026-11-04，使用者決定）：介面標籤不寫在 App 裡，由清單頂層的字串 `name`（例如 `hanser歌詞庫`）即時決定；前後空白去掉，空字串、非字串、含控制字元或超過 64 字（`MAX_PROVIDER_NAME_CHARS`）一律當作沒有，清單仍有效。`name` 與歌曲一起存在 `ManifestCache`，隨既有的 ETag／TTL 重新讀取而更新（清單失效或 404 時一併清掉）。沒有 `name`（缺、壞或尚未讀過清單）時用倉庫名 `hanser-lyrics`，它取自同一個倉庫字串 `XPRAMT/hanser-lyrics`（`repo_slug!`，網址也由它組成），不另存第二份。後端永遠在 hanser 的候選與已套用歌詞 DTO 帶 `providerName`（`provider_name_for`，其他來源不帶），前端 `lyricsProviderLabel`（`lyrics-source-label.js`）原樣顯示、不經 `tr()`；舊的 `hanser歌詞庫` 翻譯鍵已刪除。已套用的 hanser 歌詞標籤用的是行程內最近一次讀到的名稱，本次執行還沒讀過清單時顯示倉庫名。這不是專屬規則：只是各來源共用的「來源可自帶顯示名稱」欄位，目前只有 hanser 提供。
- 標題比對的共用規則（2026-11-04，使用者決定）：所有來源的標題比較（候選資格、自動套用閘門、分數、排序）一律走 `title_similarity`，取兩者較高者：完整標題相似度，以及兩邊各自去掉「結尾的括號群組」後的相似度。括號群組指 NFKC 正規化後結尾的 `(...)`、`[...]`、`【...】`（全形 `（）［］` 已折成半形），前面可有空白；只去掉最後面的，可連續去掉多組，中間的括號保留，去完會變空就保留原樣。理由：Sony 軟體會在曲名後加 `(DSEE HX)` 之類標籤，而倉庫標題是 `不眠之夜`（完整比對只有約 0.36）。只有去掉括號後才相符時，相似度乘 `STRIPPED_TITLE_FACTOR`（使用者決定 0.9）：括號常是版本標記（純音樂、伴奏、Live），不得與完全相同的標題並列滿分，否則「LOUDER」對「LOUDER (instrumental)」也是 1.0，只靠專輯名稱的雜訊分高下，純音樂版曾被排第一並自動套用；0.9 仍高於自動套用門檻 0.88，所以 `Song (DSEE HX)` 對 `Song` 仍可自動套用，`X (Live)` 對 `X` 也仍是候選，時長閘門仍是第二道防線。不用 instrumental／伴奏之類的關鍵字清單，所有括號群組一律同等對待。演出者與專輯照舊用單純的 `text_similarity`；沒有標籤清單，也沒有來源專屬分支。
- 測試：`hanser_lyrics.rs`（清單解析與壞條目、網址編碼、比對、快取／ETag／304／失敗退避、檔案抓取、兩個真實樣本 `tests/fixtures/hanser-lyrics-*.lrc`）、`lyrics.rs`（各來源共用閘門、排序優先序）、`lyrics_service.rs`（整條搜尋與自動套用）。
- 未驗證：真正的 `index.json` 與 GitHub raw 實連（清單由使用者另行產生與推送）。
