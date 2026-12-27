# Devel::Cover を libperl-rs で高速化できるか — 調査結果 (2026-12-25)

> 続報 (2026-12-27): statement / subroutine を cover_db 互換で書き出す実装と、その計測・
> Devel::Cover 1.52 との突き合わせ結果は [`fastcover/README.md`](../fastcover/README.md)。

## 結論

**できる。ただし効くのは「実行時の op カウント」ではなく「プロセスごとの固定費」。**

- 実テストスイートでの遅さの正体は、テストプロセス 1 個あたり約 0.5 秒の固定費
  (Devel::Cover 自身のロード + B モジュール経由のシンボルテーブル/optree 走査)。
- この走査を libperl-rs で書くと 100 倍以上速い (約 0.15〜0.3 秒 → 1.5 ミリ秒)。
- 実行時の文カウントは Devel::Cover 開発版で既に C のキャッシュ化が済んでおり、
  Rust で書いても言語由来の利得は無い (設計を絞れば軽くはなる)。

## 環境

- Perl 5.42.3 (x86_64-linux-thread-multi), Fedora 44
- Devel::Cover 1.52 (RPM) と開発版 HEAD e91cbab (未リリース。GH-422/GH-434 の高速化を含む)
- libperl-rs 0.4.6 (34cb4e9)

## 計測 1: 実プロジェクト (Plack のテストスイート, 154 ファイル)

| | 時間 |
|---|---|
| 素の `prove -l -r t` | 22.8s |
| Devel::Cover 1.52 | 104.3s |
| Devel::Cover HEAD | 102.1s |

差は約 80 秒 = 1 プロセスあたり約 0.5 秒。HEAD の高速化はここには効いていない。

### 1 プロセスの内訳 (HEAD, `t/Plack-Request/params.t`, 素 0.16s → 0.63s)

| 部分 | 時間 | 中身 |
|---|---|---|
| Devel::Cover のロードと初期化 | 約 0.10〜0.13s | B, B::Deparse, DB 系モジュールのコンパイル |
| `check_files` × 2 回 (CHECK 時と END 時) | 0.23s | B::walksymtable で全 CV (約 4900 個) を列挙し対象ファイルか判定 |
| `get_cover` (対象 CV の optree 走査) | 0.04〜0.08s | B / B::Deparse による走査 |
| DB 書き出し | 0.003s | |
| テスト本体の実行時オーバーヘッド | ほぼ 0 | |

何もしないスクリプト (`-e1`) でも 0.035s → 0.234s になる。

## 計測 2: 走査を Rust で書いた場合 (`proto/`, `CoverProto::scan`)

同一プロセスの END で、StashWalker による全 sub 列挙 + 対象ファイルの optree 走査
(文と分岐/条件 op の検出) を実行。

| 対象 | Rust | Devel::Cover の同等部分 |
|---|---|---|
| `lib/` 配下のみ (55 sub, 1425 op) | 0.0015s | check_files 1 回 約 0.11s + get_cover 0.04s |
| ロード済み全コード (2572 sub, 15 万 op) | 0.009s | (参考: 別ベンチで 1 秒超) |

注意: プロトタイプは Devel::Cover と同じ仕事はしていない。無名 sub、BEGIN/END ブロック、
メインスクリプト本体、条件式のテキスト化 (Deparse)、structure/digest の管理が未実装。
文の数も一致しない (146 対 293)。「桁が違う」ことの確認であり、機能等価の比較ではない。

## 計測 3: 実行時収集 (ホットループ, 文の実行 355 万回)

| | 時間 | 素との差 |
|---|---|---|
| 素の perl | 0.266s | – |
| Rust の `pp_nextstate` フック (`CoverProto::install`) | 0.274s | +0.01s (約 4ns/文) |
| Devel::Cover HEAD, statement のみ | 0.592s | うち固定費 0.20s、実行時 約 +0.13s |
| Devel::Cover HEAD, statement+branch+condition+subroutine | 1.189s | |
| Devel::Cover HEAD, 既定 (mcdc, time 込み) | 2.116s | |
| Devel::Cover 1.52, statement のみ | 1.152s | |

- Rust フックは Devel::Cover と同じ方式 (op アドレスをキーにした開番地表 + op_next と
  CopFILE ポインタによるスラブ再利用ガード)。軽いのは他の op をフックしていないことと
  状態の持ち方の差であり、言語の差ではない。
- branch/condition と time が重い。ここは未試作。perf では条件カバレッジ経路で
  `hv_common` とハッシュ計算がまだ上位に出る。

## 見積り (未実測)

固定費が「.so のロード数 ms + 走査 2ms + 書き出し数 ms」になれば、Plack スイートは
102s → 30s 弱 (素の 22.8s + 154 × 数十 ms) になる計算。機能を足したときに
この数字が保てるかは未検証。

## 設計上の要点

- **条件式テキスト (Deparse) の扱いが最大の課題。** Devel::Cover は structure を
  ファイルの digest ごとに `cover_db/structure/` にキャッシュしている。Rust 側は毎回
  「決定的な順序での番号付け」だけを行い、その digest の structure が無いときに限って
  Perl 側の Deparse を呼ぶ構成にすれば、スイート全体でファイルごとに 1 回で済む。
- **cover_db 互換で出力する** (計画の案 b)。既存の `cover` レポートが使え、
  Devel::Cover 本体との差分比較で正しさを検証できる。
- **上流への還元**: `check_files` の 0.23s は Devel::Cover 自身の XS (C) でも
  解消できる類の問題で、libperl-rs と無関係に報告する価値がある。

## libperl-rs 側で気づいた点

- `PL_ppaddr` の差し替えと `PL_op` の取得は `libperl_sys` の生 API で書けたが、
  安全なラッパは無い。
- `StashWalker` は名前付き sub のみ。無名 sub (pad 経由)、BEGIN/CHECK/INIT/END、
  main_cv、`require` したファイルのトップレベルは別途たどる必要がある。
- `Cop::file()` は毎回 `String` を確保する。ホットパスではポインタ比較用の生 API が要る。

## 未着手

- branch / condition / MC/DC の実行時収集の試作
- `cover` のマージ/レポート生成 (HEAD で Plack の DB に 5.7s。1.52 は 1.2s)
- 非スレッド perl、古い Perl (5.30〜)、fork、eval 文字列での確認

## 再現

- ベンチ用スクリプト: `bench/` (hot.pl, load.pl, 計測用 Mark.pm / Wrap.pm / Scan.pm)
- プロトタイプ: `proto/` (`cargo build --release` 後、`target/release/libCoverProto.so` を
  `blib/arch/auto/CoverProto/CoverProto.so` に、`perllib/CoverProto.pm` を `blib/lib/` に置く)
