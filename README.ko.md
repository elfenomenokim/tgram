<div align="center">

<img src="https://raw.githubusercontent.com/elfenomenokim/tgram/main/docs/logo.svg" width="96" alt="tgram">

# tgram

터미널에서 대화를 읽고, 보낸 메시지를 다시 조회해 확인하는 비공식 텔레그램 CLI입니다.

[English](README.md) · Rust 2024 · MTProto

[![license](https://img.shields.io/github/license/elfenomenokim/tgram)](LICENSE)

[설치](#설치) · [미리 보기](#미리-보기) · [명령어](#명령어) · [비교](#다른-도구와-비교)

</div>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/elfenomenokim/tgram/main/docs/demo/dark.png">
    <img src="https://raw.githubusercontent.com/elfenomenokim/tgram/main/docs/demo/light.png" width="820" alt="예시 대화 두 건을 검색하고 보내기 전에 미리 확인하는 화면">
  </picture>
</p>

## 설치

최신 안정판 Rust와 SQLite를 빌드할 C 컴파일러가 필요합니다.
아래 명령으로 설치하세요. Python이나 별도 봇은 필요 없습니다.

```sh
cargo install tgram --locked
```

소스 폴더에서는 `cargo install --locked --path .`을 쓰면 됩니다. macOS에서 오프라인 테스트를 마쳤습니다.
Linux와 Windows는 CI 설정만 있고 실행 결과는 확인하지 못했습니다.

## 미리 보기

로그인 전에도 아래 명령을 실행할 수 있습니다. 마지막 명령은 읽기 전용이라
실패하는 게 정상입니다. 예시 대화와 메시지 번호는 모두 가상입니다.

~~~console
$ tgram --version
tgram 0.1.0
$ tgram --json send me 'First note' --line 'Second note' --dry-run
{"delivery":"not_started","dry_run":true,"messages":2,"ok":true,"peer":"me","resolved":false,"sent":[],"upload":false}
$ tgram --json reply me 25 'See you there' --dry-run
{"delivery":"not_started","dry_run":true,"messages":1,"ok":true,"peer":"me","resolved":false,"sent":[],"upload":false}
$ tgram --read-only send me hello
{"error":{"code":"read_only","message":"Writes are disabled."},"ok":false}
~~~

[내 텔레그램 앱 등록 페이지](https://my.telegram.org/apps)에서 본인 계정으로
API ID와 해시를 발급받아 `TG_API_ID`, `TG_API_HASH` 환경 변수에 넣으세요.
본인 터미널에서 `tgram login`을 실행합니다. 국가 번호를 포함한 전화번호,
인증 코드, 2단계 비밀번호는 입력해도 화면에 표시되지 않습니다.
화면 녹화를 끈 개인 터미널에서는 `tgram login --qr`로 로그인할 수도 있습니다.
휴대폰의 기기 설정에서 데스크톱 연결을 선택한 뒤 QR을 스캔하세요.
승인하거나 시간이 지나면 QR이 사라집니다. 만료됐다면 다시 실행하세요.
`tgram whoami`로 계정을 확인하세요. 다른 앱의 세션 파일은 쓰지 않습니다.

~~~sh
tgram chats --unread
tgram read me --limit 5 --fields id,time,text --max-text 500
tgram search me meeting
tgram message https://t.me/telegram/1 --context 2
tgram watch me --limit 1 --timeout 60
tgram sync me --limit 100
tgram find 회의
tgram export notes.jsonl
tgram export notes.md --format markdown
~~~

## 명령어

**대화방을 고르는 법.** 저장한 메시지는 `me`, 다른 대화는 `@사용자명`,
정확한 방 이름 또는 `chats`에 표시된 부호까지 포함한 ID로 지정합니다.
첫 인자 대신 `--chat PEER`를 써도 됩니다. 음수를 받지 않는 도구에서는
`id:-42`처럼 적으세요. Web K의 음수 ID가 일반 그룹과 슈퍼그룹에 동시에
맞으면 `ambiguous_peer`로 멈춥니다. 로그인 인증용 서비스 메시지는 제외합니다.

| 할 일 | 명령 |
|---|---|
| 안 읽은 대화, 연락처, 멤버 | `chats [--unread]`, `unread`, `contacts`, `members PEER` |
| 최신순으로 읽기와 검색 | `read PEER`, `search [PEER] QUERY` |
| 한 건과 앞뒤 대화 | `message PEER ID` 또는 `message LINK`. `--context 0..49`로 앞뒤 건수를 지정합니다. |
| 답글, 채널 댓글, 포럼 주제 | `thread PEER ID`, `comments PEER POST_ID`, `topics PEER` |
| 첨부 파일 이어받기 | `download PEER ID FILE`. 새 파일명을 지정하세요. 같은 첨부 파일의 .part가 있으면 512 KiB 단위로 이어받습니다. |
| 메시지와 답장 | `send PEER TEXT`, `send --chat PEER --text TEXT`, `reply PEER ID TEXT` |
| 파일, 음성, 사진 묶음 | `upload PEER FILE [--caption TEXT]`, `voice PEER FILE --duration SECONDS`(Ogg Opus), `album PEER PHOTO PHOTO ...`(2~10장) |
| 투표와 반응 | `poll PEER QUESTION OPTION OPTION ...`(보기 2~10개), `react PEER ID EMOJI`. 반응을 지우려면 `-`를 넣습니다. |
| `--yes`로 확인해야 하는 명령 | `edit PEER ID TEXT`, `delete PEER ID`(모두에게서 삭제), `forward 받는방 원래방 ID`, `pin PEER ID`, `mark-read PEER`, `logout` |
| 셸 자동 완성 | `completions bash`. zsh, fish, powershell, elvish도 지원합니다. |

목록은 기본 20건, 최대 100건입니다. 읽어도 읽음 표시를 보내지 않습니다.
`read`와 `search`는 `--since`(메시지 번호 또는 ISO 시각 이후), `--before`(지정 시각 이전),
`--from`(보낸 사람 ID), `--media`(예: photo, voice)를 받습니다.
기준값 자체는 제외하고 시간대를 생략하면 UTC입니다. 서버에서 처리할 수 있는
발신자·시각·미디어 조건을 먼저 적용하고, 결과를 받아 다시 확인합니다.
`--scan-limit N`은 확인할 후보 수입니다(기본 1,000건, 최대 10,000건).
`scanned`는 실제 확인한 건수입니다. `exhausted: false`면 검색 결과나 후보 수가
한도에 닿아 뒤에 더 있는지는 확인하지 못했다는 뜻입니다.
링크 미리보기는 안에 든 사진·문서가 아니라 `media_type: web_preview`로 표시합니다.
MP4를 올릴 때는 영상 길이와 회전을 반영한 가로·세로 크기를 읽습니다.
정보를 읽지 못하면 업로드하지 않습니다.

**보내기 전 확인.** 계정에 변화를 주는 명령은 모두 `--dry-run`으로
미리 확인할 수 있습니다. 이때는 접속하지 않으므로 실제 상대방, 권한이나
파일 내용까지 확인하지는 않습니다. `send`와 `upload`에서 `--line TEXT`를
반복하면 한 건씩 따로 보냅니다. 한 번에 최대 5건, 한 건에 4,096자까지 쓸 수 있습니다.
파일 설명은 1,024자까지입니다. 기본은 서식과 링크 미리 보기 없는
일반 텍스트입니다. 메시지, 답장, 수정, 파일 설명에는 `--markdown`을 쓸 수 있습니다.
메시지, 답장, 파일, 음성, 투표를 조용히 보내려면 `--silent`를, 보낼 시각을 정하려면
`--schedule 2030-01-01T12:00:00Z`처럼 적으세요. 실제 예약 가능 기간은 서버가 정합니다.

한 방에 연이어 보낼 때는 1.5초 간격을 둡니다. 중간에 끊기면 `ok`와
`sent`의 메시지 번호를 먼저 확인하세요. `delivery`는 전송 전(`not_started`),
결과 불명(`unknown`), 보냈지만 재확인 전(`sent_unverified`), 확인 완료(`confirmed`)를
구분합니다. 일부만 보냈거나 결과가 불분명하면 자동으로 다시 보내지 마세요.
예약은 예약 목록에 들어갔는지만 확인합니다. 고정, 삭제, 반응, 읽음 처리는
서버 응답을 기준으로 합니다. 확인된 보내기, 답장, 업로드, 사진 묶음, 음성,
스티커, 투표, 전달은 `state/watch.lock`이 잡혀 있을 때 `state/watch.poke`를
갱신합니다. 실행 중인 감시자는 이 파일의 수정 시각을 1초마다 살펴 바뀌면
현재 커서 뒤를 따라잡으므로, 같은 로그인에서 보낸 메시지도 30초 유휴 확인을
기다리지 않습니다. `edit`와 `delete`는 텔레그램이 확인한 뒤
`state/archive.sqlite`에 이미 있는 메시지만 고치거나 지우며 보관 커서는
옮기지 않습니다. 이 로컬 갱신이 실패해도 텔레그램 성공은 그대로이고 JSON에
`"archive":"not_updated"`가 붙습니다. `flood_wait`나 `slow_mode`가 뜨면
`error.retry_after`에 나온 초만큼 기다리세요. 조회 중 `flood_wait`가 5초 이하면
명령당 한 번(데몬은 주기당 한 번) 기다렸다가 다시 조회합니다. 기다린 시간은
JSON의 `waited_seconds`에 나옵니다. `--flood-wait 0`으로 끄거나 1~5초로
조정할 수 있습니다. 쓰기 명령, 대화형 화면, 보관량을 줄이는 동기화는 재시도하지 않습니다.

**예약 관리.** `scheduled PEER`로 보낼 시각이 빠른 순서대로 봅니다.
목록의 `scheduled_id`로 취소하거나 시각을 바꾸세요. 예를 들어
`cancel PEER scheduled:7 --yes` 또는
`reschedule PEER scheduled:7 --schedule 2030-01-01T12:00:00Z --yes`입니다.
7은 예시입니다. 10초보다 더 뒤의 시각을 지정하세요. 두 명령 모두 처리 후 목록을 다시 확인합니다.
예약 결과에는 기존 `id` 외에 `scheduled: true`, `scheduled_id`, `scheduled_at`이 붙습니다.
예약 번호는 일반 메시지 번호와 겹칠 수 있으니 숫자만 떼어 `delete`에 쓰지 마세요.
`delete`는 `scheduled:`가 붙었거나 아직 그 방에 예약된 번호를 거부하지만,
예약 목록에서 사라진 번호는 숫자만으로 구별하지 못합니다.

### 계정과 설정

`--profile work`를 붙이면 `~/.config/tgram/work/config.toml`을 씁니다.
기본 프로필 이름은 `default`입니다. 로그인 후 읽기 전용으로 제한하는 예시입니다.

~~~toml
read_only = true
allow = ["me", "@example"]
block = ["-1000000000042"]
block_write = ["@example"]
~~~

- `api_id`(정수), `api_hash`, 선택 항목인 `phone`을 설정할 수 있습니다.
  환경 변수 `TG_API_ID`, `TG_API_HASH`, `TG_PHONE`을 먼저 읽고,
  그다음 `env_file`에 지정한 파일의 key=value 값, 마지막으로 TOML 값을 씁니다.
  전화번호를 지정하면 계정과 일치해야 합니다.
- 프로필 폴더 안의 `account.session`과 `state/`가 기본 경로입니다.
  `session`과 `state`는 계정마다 다르게 두세요. `--config FILE`은 설정 파일만
  바꿉니다. 환경 변수는 `TGRAM_PROFILE`, `TGRAM_CONFIG`, `TGRAM_SESSION`, `TGRAM_STATE`입니다.
- `TGRAM_READ_ONLY=1` 또는 `--read-only`는 계정 변경을 막지만 로컬 파일 저장은 허용합니다.
  `TGRAM_ALLOW`, `TGRAM_BLOCK`, `TGRAM_BLOCK_WRITE`는 쉼표로 구분한 항목을 목록에 추가합니다.
  허용 목록에는 부호를 포함한 ID, 사용자명, `me`를 씁니다. 차단은 별칭, 방 이름,
  숫자 표기도 확인하며 허용보다 우선합니다. 허용한 대화에 인용된 다른 사람의 글까지 가리지는 않습니다.
- 세션과 평문 보관 파일은 본인만 읽도록 보관하세요. Unix 파일 권한은 0600입니다.
  네트워크 명령은 세션 잠금을 잡고 서로 차례를 지킵니다. 실행 중인 `watch`는
  수명 동안 `state/watch.lock`을 잡으며, 세션 잠금은 시작할 때만 잡았다가 계정을
  확인한 뒤 메모리 세션 덮개로 바꾸고 풀어 줍니다. 그래서 `chats`, `read`, `sync`
  같은 다른 명령이 감시자 옆에서 함께 실행됩니다. 두 번째 감시자는 실행 중인
  감시자의 PID가 적힌 `busy`를 받습니다. `login`과 `logout`은 감시자가 실행 중이면
  먼저 감시자를 멈추라고 안내하며 거부합니다. 공용 대기 파일(`flood`)은 감시자와
  다른 명령 모두에 적용됩니다. 다른 명령은 사용 중인 세션 잠금을 최대 10초까지
  75 ms 간격으로 기다린 뒤 `busy`를 돌려줍니다. `--no-wait`는 바로 `busy`로
  끝냅니다. `login`, `logout`과 감시자 잠금은 기다리지 않습니다. 기다림은 접속이나
  전송 전에 끝나므로, 쓰기 명령이 잠금 때문에 `busy`가 되면 `delivery`는
  `not_started`로 남습니다. 1초 넘게 기다렸으면 JSON에 `lock_waited_seconds`가
  붙습니다.

### 내 컴퓨터에 저장하고 검색하기

`sync PEER`를 처음 실행하면 최근 한 페이지를 저장합니다. 그다음부터는 마지막으로
저장한 번호 뒤에 온 메시지를 오래된 순서대로 가져옵니다.
이전 기록은 `older_exhausted`가 참이 될 때까지 `sync PEER --backfill`로 이어 받습니다.
`sync PEER --refresh`는 최근 저장한 메시지를 다시 확인해 수정 내용을 반영하고,
더 이상 볼 수 없는 메시지는 로컬 검색에서 제외합니다. 한 번에 방마다
`--limit`건까지 처리합니다. 여러 방을 나열하거나 `sync --unread`로 읽지 않은
방을 한꺼번에 지정하면 요청 사이에 간격을 둡니다.
`find`의 `coverage`는 검색한 방마다 로컬에 저장한 범위와 건수를 보여 줍니다.
그 사이의 모든 메시지를 저장했다는 뜻은 아닙니다.

`find`, `top`, `timeline`에는 한 방을 정해 먼저 동기화하는 `--sync`가 있습니다.
방은 `--chat PEER` 또는 위치 인자(`find --sync PEER QUERY`, `top --sync PEER`,
`timeline --sync PEER`)로 지정합니다. tgram은 그 방을 한 번만 찾아 100건씩
쪽을 넘기며 가장 최근 메시지까지 동기화하고(최대 20쪽, 요청 간격 유지) 그 방만
조회합니다. `--limit`은 조회 결과에만 적용되고 동기화 쪽 수에는 영향을 주지
않습니다. 저장한 기록이 없는 방은 같은 규칙으로 최대 20쪽을 거꾸로 받습니다.
응답에는 `"sync":{"fetched":N,"complete":true|false,"older_complete":true|false}`가
붙습니다. `complete`는 최신 메시지까지 따라잡았는지, `older_complete`는 보관
파일의 `older_exhausted` 값입니다. 둘 중 하나라도 거짓이면 이어 받을
`tgram sync ...` 명령이 `note`에 들고, `older_complete`가 거짓인 동안에는
나중 `--sync`가 `complete:true`를 보고해도 `tgram sync PEER --backfill` 안내를
유지합니다. 방이 없거나 여러 방과 겹치면 사용법 오류이고, 어느 쪽이든 동기화가
실패하면 결과 없이 오류를 돌려주며 이미 저장한 쪽은 남습니다. `--sync`가 없으면
세션을 열지 않고 로컬 보관 파일만 읽습니다.

`find QUERY`는 로컬 SQLite에서 검색합니다. `다음주회의일정표` 안의 `회의일`은
FTS5 세 글자 색인으로, `회의`처럼 짧은 말은 문자열로 찾습니다. `find`와
`export`에 `--chat`과 방 ID를 주면 한 방만 고릅니다. JSONL이나 Markdown으로
내보낼 때는 새 파일명을 쓰세요. 화면 출력 제한은 내보낸 파일에 적용되지 않습니다.

`watch PEER`는 서버에서 알림을 받아 `ready`, `message`, `end`를 JSON 한 줄씩
출력합니다. 시작하거나 연결이 끊겼다가 돌아올 때만 기록을 조회해 빠진 메시지를 채웁니다.
재실행할 때는 `--after ID`를 쓰세요. `--timeout SECONDS`, `--limit N`으로
종료 조건을 정할 수 있습니다. `--exec PROGRAM`은 셸을 거치지 않고 메시지를
한 건씩 표준 입력에 넘깁니다. 프로그램이 실패하면 감시를 멈춥니다.
조회 전에 삭제된 메시지는 복구할 수 없습니다. 텔레그램은 계정 업데이트를 한
연결에만 보낼 수 있으므로, 감시자는 연결이 끊기거나 업데이트 구간이 빈 뒤에도,
`state/watch.poke`가 바뀌면(1초마다 확인), 그리고 30초 동안 업데이트가 오지
않으면 현재 커서 뒤의 메시지를 기존 따라잡기로 다시 조회합니다. 커서 덕분에
같은 메시지를 두 번 출력하지 않습니다. 감시자는 `ready` 전에 메모리 세션
덮개로 바꾼 뒤 텔레그램에 `updates.getState`를 요청해 그 상태를 덮개에 넣고,
그 상태부터 따라잡는 업데이트 스트림을 시작한 뒤 아래의 기존 로컬 커서
따라잡기를 그대로 씁니다. 따라서 세션 파일에 남은 오래된 업데이트 상태 때문에
첫 실시간 메시지가 늦어지지 않습니다. 감시자는 세션 파일을 읽기 위해 열어 두지만
스트림 동안에는 세션 잠금을 잡지 않습니다.

`watch PEER --cache`는 감시하는 한 방을 로컬 보관 파일에 계속 저장합니다.
시작하면 보관 파일의 커서를 읽으며, 한 번도 동기화하지 않은 방은 `--sync`처럼
최대 20쪽의 기록을 거꾸로 받습니다. 그다음 커서부터 100건씩 쪽을 넘기며 최신
메시지까지 따라잡고(간격은 `--sync`와 같음) 실시간 업데이트를 받습니다. 새 메시지
한 건의 행과 보관 커서는 한 트랜잭션으로 먼저 저장한 뒤에 그 JSON 줄을 출력하며,
이미 보관한 메시지는 건너뜁니다. 수정·삭제는 이 방의 보관 기록만 바꿉니다.
연결이 끊기거나 업데이트에 빠진 구간이 생기면 이어 받은 뒤 계속하며 같은 메시지를
두 번 출력하지 않습니다. 보관 파일 SQLite 연결은 대기 시간 제한을 쓰고, 저장한
커서는 뒤로 움직이지 않으며, 늦게 도착한 오래된 쪽이 새 수정 내용을 덮거나 삭제한
메시지를 되살리지 못합니다. `--cache`가 없으면 기존 `watch`와 같습니다.

### 대화방 관리

`folders`로 목록을 봅니다. 개인 폴더는 `folder-create NAME PEER ...`로 만들고,
`folder-add PEER ID`로 방을 넣거나 `folder-remove PEER ID`로 뺍니다.
`folder-delete ID`는 방이 아니라 폴더만 없앱니다. 공유 폴더는 조회만 합니다.

- `archive PEER`와 `unarchive PEER`는 대화방을 보관하거나 되돌립니다.
  `mute PEER`는 알림을 끄고 `unmute PEER`는 다시 켭니다.
  `--duration SECONDS`를 주면 그 시간 동안만 끕니다.
  공개방에는 `join @handle`로 참여하고, 비공개 초대는 `t.me/+HASH`나
  `t.me/joinchat/HASH` 링크로 `join`합니다. `--yes` 없이 초대 링크를 쓰면
  `title`, `kind`, `member_count`, `approval_needed`만 보여 주고
  (`joined: false`) 참여하지 않습니다. `--yes`를 주면 참여합니다. 참여 전에
  차단 정책을 확인하며, 초대가 대화방 신원을 숨겨 정책을 확인할 수 없으면
  거부합니다. `leave PEER`로 그룹이나 채널에서 나가고, 직접 만든 방은 `delete-chat PEER --yes`로 모두에게서 지웁니다.
- `invite PEER`는 내가 관리하는 대화방의 활성 초대 링크를 `count`와
  `invites`로 보여 줍니다. `invite PEER --create --yes`는 링크를 새로 만들어
  돌려줍니다. 초대 해시는 오류 메시지나 로그에 넣지 않습니다.
- `create-group TITLE [--about TEXT] [--user PEER ...]`은 그룹을,
  `create-channel TITLE [--about TEXT]`은 방송 채널을 만듭니다. 둘 다 `--yes`가
  필요하고 `--dry-run`은 만들 요청을 보여 줍니다. 성공하면 `chat_id`를
  출력합니다. 텔레그램이 결과를 확정하지 못하면 `delivery`는 `"unknown"`으로
  남고 다시 시도하지 않습니다.
- `ban`, `unban`, `kick`, `promote`, `demote` 뒤에 `GROUP USER`를 씁니다.
  슈퍼그룹과 채널에서 쓰며 `kick`은 일반 그룹도 됩니다. 승격하면 기존 관리자
  권한을 고정·삭제 권한으로 교체합니다. 차단을 풀면 이용 제한도 해제됩니다.
- `stickers`는 스티커 팩 목록, `stickers --emoji 🌙`는 이모지 검색입니다.
  `stickers --pack NAME`으로 번호를 보고 `sticker PEER NAME ID`로 보냅니다.

이 변경 명령은 모두 `--dry-run`으로 미리 볼 수 있고 실행에는 `--yes`가 필요합니다.
그룹·폴더 명령은 서버 응답까지만 확인합니다. 저장한 메시지에서 반응은 태그로
쓰입니다. 프리미엄이 필요하면 `premium_required`를 반환합니다.

### 저장한 대화 분석과 보관량 설정

~~~sh
tgram find '보고서 [0-9]+' --regex
tgram top --limit 10 --yaml
tgram timeline --by hour
tgram sync --unread --parallel 2
tgram daemon --unread --interval 300
tgram prune --keep 500 --dry-run
~~~

`top`은 많이 보낸 사람 순으로, `timeline`은 UTC 기준 날짜 또는 시간별로
건수를 보여 줍니다. 둘 다 `--chat`으로 방을 고르며, `--sync`에서는 ID뿐 아니라
정확한 방 이름도 받습니다. 정규식 검색은 regex-lite 문법으로 저장한 대화를 훑습니다.
한 번 실행하는 명령에서는 JSON 대신 `--yaml`을 쓸 수 있습니다.

`--parallel 1..4`로 동시에 동기화할 방 수를 정합니다(기본 1).
요청은 간격을 두고 시작하며 도중에 실패해도 저장한 방은 `synced`에 남습니다.
`daemon`은 지정한 방이나 `--unread`에 해당하는 방을 주기적으로 읽습니다.
실행 사이에는 세션을 놓아 다른 명령이 쓸 수 있습니다. 기본 간격은 300초이고
`--cycles N`으로 횟수를 정합니다. 조회 대기 한도를 넘으면 멈춥니다.

`prune --keep N`은 방마다 최근 N건을 남깁니다. `--chat ID`로 한 방만 고를 수
있습니다. `--dry-run`으로 건수를 확인하고 `--yes`를 붙이면 이전 사본과
색인을 지웁니다. `sync --keep N --yes`는 동기화한 방마다 같은 기준을 적용합니다.
텔레그램 원본은 그대로라서 남아 있는 기록은 다시 받을 수 있습니다.

### 터미널에서 대화하기

`tgram ui`에서 방 번호를 고르세요. `older`, `newer`, `latest`로 페이지를
넘기고, `back`으로 목록에 돌아가거나 `q`로 끝냅니다. `reply N TEXT`로
화면의 N번째 메시지에 답장을 쓰고 `send`를 입력해야 전송됩니다.
`--read-only`에서는 답장을 막습니다. `play N`은 음성을 임시 파일로 받아
설치된 플레이어(ffplay, mpv, afplay, paplay)로 재생합니다. Ogg Opus를
지원하는 플레이어가 필요합니다. `play N 1.5`처럼 0.5~2.0 사이의 속도를 덧붙일
수 있습니다. ffplay에는 `-af atempo=RATE`, mpv에는 `--speed=RATE`, afplay에는
`-r RATE`를 넘깁니다. paplay는 속도 옵션이 없어 속도를 지정하면 건너뛰고,
속도를 지정하지 않을 때만 대체로 씁니다. 속도를 지원하는 설치된 플레이어가
없으면 한 줄짜리 `playback_failed` 오류를 돌려주고 재생하지 않습니다. 속도가
잘못되면 안내 한 줄만 보여 주고 재생하지 않습니다.

### 에이전트 연동

파이프로 읽으면 JSON입니다. 터미널에서는 `--json`을 붙이세요.
성공은 종료 코드 0, 실패는 1이며 오류 형식은
`{"ok":false,"error":{"code":"...","message":"..."}}`입니다.
알 수 없는 옵션이나 잘못된 인자는 `usage` 코드와 종료 코드 1을 유지하며,
옵션과 하위 명령, 가까운 유효 옵션이 있으면 함께 알려 줍니다. 메시지 본문,
전화번호, 인증 코드 같은 인자 값은 오류 메시지에 적지 않습니다.
`--fields id,text`로 열을 고르고 `--max-text N`으로 응답이나 이벤트마다
메시지 본문 총 글자 수를 제한합니다. 줄인 응답에는 `truncated:true`가 붙고
전송 결과에는 ID가 남습니다. `tgram --profile work --max-text 2000 mcp`는
표준 입출력으로 JSON-RPC를 한 줄씩 주고받습니다. chats, unread, read, search,
message, topics, find, preview만 제공합니다. 전송, 계정 변경, 프로그램 실행,
파일 내보내기는 할 수 없습니다.

## 다른 도구와 비교

전송 도중 터미널이 멈추면 같은 메시지를 두 번 보낼 수 있습니다. tgram은 서버가
돌려준 번호를 남기고 해당 방에서 다시 읽어 확인합니다. 다른 기능이 더 중요하면
아래 도구도 살펴보세요.

| 비교 대상 | tgram에서 쓸 수 있는 기능 | 비교 대상이 더 나은 점 |
|---|---|---|
| [tgcli](https://github.com/dgrr/tgcli) | 여러 방 동시 동기화, 보관량 설정, 폴더, 스티커, 멤버 관리, 그룹 만들기와 비공개 초대 | — |
| [tg-cli](https://github.com/jackwener/tg-cli) | 정규식 검색, 발신자별·시간별·일별 통계, YAML | 더 다양한 기본 통계 명령 |
| [tg](https://github.com/paul-nameless/tg) | 대화방 선택, 답장, 음성 재생과 속도 조절 | 다양한 단축키 |
| [telegram-sync-cli](https://github.com/neoromantic/telegram-sync-cli) | QR 로그인, 로컬 검색, 읽기 전용 동기화 데몬 | 실시간 저장과 음성 받아쓰기. tgram 데몬은 주기적으로 저장합니다. |

2026년 12월 17일 각 프로젝트 문서와 소스에서 확인한 기능입니다.
서버에서 모두 실행해 봤다는 뜻은 아닙니다. 속도는 아래 두 도구와 비교했습니다.

### 측정 결과

2026년 12월 17일 Apple M5 Pro, macOS 27.0에서 각 명령을 한 번씩 예열하고
순서를 바꿔 가며 15번 실행한 중앙값입니다. 프로세스 시작부터 종료까지 재고
`wait4`로 각 프로세스의 최대 상주 메모리를 읽었습니다. 세 도구에 같은 가상 대화를
넣고 파일에 출력한 본문 100건이 일치하는지 확인했습니다. **로컬 검색 시간**이며
텔레그램 서버에서 가져오는 시간은 아닙니다.

| 도구 | 시작 | 최대 메모리 | 100건 검색 | 최대 메모리 |
|---|---:|---:|---:|---:|
| tgram (현재 소스) | 6.85 ms | 6.61 MiB | 6.34 ms | 9.95 MiB |
| tgram 0.1.0 (이전 빌드) | 7.19 ms | 8.02 MiB | 7.01 ms | 10.33 MiB |
| tgcli 0.3.7 | 9.19 ms | 11.73 MiB | 28.21 ms | 17.62 MiB |
| tg-cli 0.6.0 | 345.72 ms | 68.64 MiB | 226.05 ms | 68.33 MiB |

시작은 `--version`, 검색은 `tgram find sample --limit 100 --json`,
`tgcli --output json messages search sample --limit 100`(FTS 꺼짐),
`tg search sample --limit 100 --json`(kabi-tg-cli)으로 쟀습니다.
Rust는 릴리스 빌드, Python은 별도 가상 환경을 썼습니다.
tgram은 두 빌드 모두 0.1.0입니다. 이전 빌드는 페이지 조회와 저장 기능을
확장하기 전에 보관한 실행 파일입니다. 컴퓨터의 부하에 따라 시간이 달라지므로
같은 표 안에서 비교하세요.

## 한계

실계정에서 채널 읽기, 검색, 감시 시작 시 빠진 메시지 복구를 확인했습니다.
QR 로그인, 관리 권한, 연결이 끊긴 뒤의 복구, 영상 재생은 끝까지 확인하지 못했습니다.
Telethon 세션 가져오기와 비밀 대화는 지원하지 않습니다.

[기여 안내](CONTRIBUTING.md) · 테스트: `cargo test --locked`

[MIT 라이선스](LICENSE) · 텔레그램과 제휴하거나 공식 승인을 받은 제품이 아닙니다.
