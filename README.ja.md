<p align="right">
  <a href="README.md">English</a> | <strong>日本語</strong>
</p>

# kura

`kura` は、手元の Git リポジトリをホストごとのディレクトリ構成で整理し、ファジー検索で素早く見つけ出すための CLI ツールです。選んだリポジトリのパスを標準出力へ返すだけなので、`cd` での移動やエディタの起動など、シェル側の好きな処理にそのまま組み込めます。

リポジトリ: <https://github.com/22mb/kura>

## インストール

```sh
brew install 22mb/tap/kura
```

macOS / Linux（`amd64`・`arm64`）向けのビルド済みバイナリが配布されているため、Rust の開発環境は不要です。事前の `brew tap` や `brew trust` も要りません。なお、crates.io への公開は行っていません。

実行時に必要な外部コマンドは `git` のみです。

### `kura get` の認証設定

`kura get` は対象ホストを問わず HTTPS 経由で `git clone` を実行し、認証処理は `git` の credential helper に委ねます。GitHub を使っていて `gh` コマンドが導入済みなら、一度だけ次のコマンドを実行しておくと `gh` の認証情報をそのまま利用できます。

```sh
gh auth setup-git
```

## コマンド一覧

| コマンド | 内容 |
|---|---|
| `kura [-q\|--query <query>]` | セレクタを起動し、選んだリポジトリの絶対パスを出力する。`-q` / `--query` を付けると初期クエリ入りで開き、候補が 1 件だけなら UI を出さずにそのパスを直接出力する。 |
| `kura list [-p\|--full-path]` | ルート配下のリポジトリを相対パス順で 1 行ずつ出力する。既定では相対パス（`host/owner/repo`）、`-p` / `--full-path` 指定時は絶対パスを出力する。 |
| `kura get <spec>` | 指定したリポジトリをルート配下へクローンし、パスを出力する。すでにクローン済みなら再クローンせず既存のパスを返す。 |
| `kura create <spec>` | 新規ディレクトリを作成して `git init` を実行し、パスを出力する。出力先がすでに存在する場合はエラーになる。 |
| `kura root` | 現在有効なルートディレクトリのパスを出力する。 |
| `kura -h \| --help` | ヘルプを表示する。 |
| `kura -V \| --version` | バージョンを表示する。 |

### リポジトリ指定（`<spec>`）の書式

`<spec>` には以下のいずれかを渡せます（末尾の `.git` は自動で取り除かれます）。

- `owner/repo` — ホストを `github.com` として扱う省略形
- `host/owner/repo` — ホスト明示形式（ホスト部には `.` が必須）。`gitlab.com/group/sub/repo` のような多階層のグループもそのまま扱える
- URL / SCP 形式 — `https://...`、`http://...`、`ssh://...`、`git://...`、`git@host:owner/repo`

## シェルとの連携

サブプロセスからは呼び出し元シェルのカレントディレクトリを変更できないため、`kura` は選んだパスを標準出力に書き出す役割に徹しています。シェルの設定ファイルに関数を定義して組み合わせてください。

**fish:**

```fish
function repo
    set -l target (kura -q "$argv"); and cd $target
end

function edit-repo
    set -l target (kura -q "$argv"); and $EDITOR $target
end
```

**zsh / bash:**

```sh
repo() {
    local target
    target=$(kura -q "$*") && cd "$target"
}

edit-repo() {
    local target
    target=$(kura -q "$*") && "$EDITOR" "$target"
}
```

出力をいったん変数に受けてから `cd` を呼んでいるのには理由があります。もし `cd (kura)` のように直結してしまうと、セレクタをキャンセルして出力が空になったときに引数なしの `cd` が走り、意図せずホームディレクトリへ移動してしまいます。

## セレクタのキー操作

| キー | 操作 |
|---|---|
| `Enter` | 選択中のリポジトリを確定する |
| `Esc` / `Ctrl-C` | パスを出力せず中断する |
| `↑` / `↓` / `Ctrl-P` / `Ctrl-N` / `Ctrl-K` / `Ctrl-J` | 候補リストのカーソルを上下に移動する |
| `←` / `→` / `Ctrl-B` / `Ctrl-F` | 入力欄のカーソルを左右に移動する |
| `Home` / `End` / `Ctrl-A` / `Ctrl-E` | 入力欄の先頭・末尾へ移動する |
| `Backspace` | カーソル直前の 1 文字を削除する |
| `Del` / `Ctrl-D` | カーソル位置の 1 文字を削除する |
| `Ctrl-U` | カーソルより前をすべて消去する |
| `Ctrl-W` | カーソル直前の単語を削除する |

## ルートディレクトリ

リポジトリを格納するルートディレクトリは、次の優先順位で決まります。

1. 環境変数 `KURA_ROOT`（空でない場合）
2. `git config kura.root`
3. `~/kura`

リポジトリは `<root>/<host>/<owner>/<repo>` の構造で配置されます（サブグループを含む場合はその階層も維持されます）。

すでに `ghq` で管理しているディレクトリをそのまま流用したい場合は、次のように設定してください。

```sh
git config --global kura.root ~/ghq
```

## 終了コード

| コード | 意味 |
|---|---|
| `0` | 正常終了 |
| `1` | セレクタで中断した、候補が選択されなかった、またはルート配下にリポジトリが 1 件もない |
| `2` | エラー（不正な引数、`git` コマンドの失敗、ホームディレクトリの取得失敗など） |

## 開発

CI ではプルリクエストおよび `main` ブランチへのプッシュ時に次のチェックを実行しています。

```sh
cargo clippy --all-targets -- -D warnings
cargo fmt --check
cargo test
```

手元の変更をビルドして `~/.cargo/bin` で試すには以下を実行します。

```sh
cargo install --path .
```

## 謝辞

`kura` のホスト別ディレクトリ構成は [ghq](https://github.com/x-motemen/ghq) に、インラインのファジー検索による操作感は [fzf](https://github.com/junegunn/fzf) に着想を得ています。

## ライセンス

MIT
