# LibPerlRs::Cover — Devel::Cover と出力互換のカバレッジ収集を Rust で書く実験

libperl-rs 0.4.9 + 未リリースの `walk_tree_from` (hkoba/libperl-rs#44) で書いた XS モジュール。statement と subroutine のカバレッジを収集し、
Devel::Cover 1.52 の cover_db 形式で書き出す。レポートは Devel::Cover の `cover` コマンドを
そのまま使う。

```sh
perl Makefile.PL && make && make test
HARNESS_PERL_SWITCHES=-MLibPerlRs::Cover prove -l -r t   # 要 PERL5LIB か install
cover
```

実験であり、branch / condition / pod / time は未対応 (下の「未対応」を参照)。

## 結果 (2026-12-27, perl 5.42.3 thread-multi, Devel::Cover 1.52, Linux x86_64)

### 速度

Plack のテストスイート (154 ファイル、fork した子を含め 199 プロセス):

| | 時間 |
|---|---|
| 素の `prove -l -r t` | 20.3〜20.6s |
| Devel::Cover 1.52 (`-coverage statement,subroutine`) | 82.7s |
| LibPerlRs::Cover | 22.5s |
| LibPerlRs::Cover, `prove -j8` | 4.1s |

1 プロセスあたり (`/usr/bin/perl` を直接起動、15 回の最小値):

| | 素 | LibPerlRs::Cover | Devel::Cover 1.52 |
|---|---|---|---|
| `-e1` | 1.5ms | 3.2ms | 114ms |
| `t/Plack-Request/params.t` | 76ms | 89ms | 283ms |
| `bench/hot.pl` (文の実行 355 万回) | 232ms | 262ms | 1129ms |

params.t での上乗せ 13ms のうち、INIT 時の処理が約 1.8ms、END 時の走査と書き出しが約 4ms
(`LIBPERLRS_COVER_TIMING=1` で表示)。残りはロードと、`$^P` による最適化抑止・フックの分。

### Devel::Cover 1.52 との一致

比較は `tools/dump-db.pl` (Devel::Cover::DB で読み、ファイル・基準・行ごとに値を並べる) の
出力の diff。同じ行の中での文の順序は比べていない。

- **Devel::Cover 自身のテスト用スクリプト 124 本**: 113 本で完全一致。9 本は下の「既知の差」の
  1〜4 で説明がつく。`exec_die` は Devel::Cover の内部関数を差し替えて書き出しを失敗させる
  テストで、比較の対象にならない。`multiconcat` は 1.52 側が終了せず比較できない。
- **Plack**: 7929 行のうち、説明のつかない差は無し。差が出るのは次の 3 種類。
  - `lib/Plack/Util.pm:145-148` — `eval {...} || do {...}` の中の文。1.52 は報告しない (既知の差 3)。
  - `lib/Plack/Util/Accessor.pm:2` の `BEGIN` の呼び出し回数。1.52 は 165、こちらは 139。
    同じブロックの文は 1.52 でも 139 回なので、1.52 側の数え違いと見ている (原因は未確認)。
  - `lib/HTTP/Server/PSGI.pm` の 17 行。リクエストボディがヘッダと同じ read で届くかどうかで
    通る経路が変わる箇所で、プロセスの速さに左右される。合計は一致する (178 行 + 181 行 = 123)。
    4 回の実行のうち 1 回は 1.52 と全行一致した。
- `prove -j8` での結果は、直列実行と全行一致。
- `cover` の text / html レポートは、この DB からそのまま生成できる (Sereal と JSON の両形式)。

## 仕組み

- **実行時**: `PpHook` で `pp_nextstate` を差し替え、op アドレスをキーにした表を 1 つ増やすだけ。
  ファイルの選別は実行時には行わない。`OpFreeHook` で、解放された op のカウントを 0 に戻す
  (同じアドレスに別の文がコンパイルされても混ざらない)。
  `pp_padrange` (複数の `my` 文を 1 op にまとめる最適化で飛ばされる文を数える) と
  `pp_exec` (exec の前に書き出す) もフックする。
- **INIT 時**: INIT / END ブロックと、対象ファイルの名前付き sub を `Cv::refcnt_inc` で
  参照を持って覚えておく (perl は INIT / END を実行後にリストから外して解放する。名前付き sub は
  実行中に再定義・削除されても報告できるように)。
- **END 時**: main、BEGIN / CHECK / INIT / END、全ての名前付き sub とその pad の中の無名 sub を
  `CvWalker::visit_tree` でたどり、`Op::walk` で op 木から文を拾って表を引く。
  Devel::Cover が B と B::Deparse で行う部分。
- **書き出し**: `runs/<id>/cover.14` と `structure/<digest>` を、Devel::Cover::DB::IO と同じ規則で
  選んだ形式 (Sereal があれば Sereal、無ければ JSON) で書く。エンコーダと MD5 は自前。
- **structure の共有**: カウントは配列の位置で対応づけられるので、同じファイルを報告する
  全プロセスが位置について合意する必要がある。Devel::Cover は毎プロセス、全 structure ファイルを
  読み戻す。ここでは structure の隣に `<digest>.units` (sub ごとの文の行番号の一覧、テキスト) を置き、
  flock した上で自分の sub を探し、無いものだけ追記する。structure ファイルを書くのは
  追記があったときだけ。`cover` は名前にドットのあるファイルを読まない。

## Devel::Cover 1.52 との既知の差

1.52 の方が拾わないもの (いずれも Devel::Cover の開発版では報告される):

1. `class` 機能の `method`、`my sub` の中の文。
2. 同じ行にある複数の無名 sub。1.52 は 1 つにまとめ、どれか 1 つの回数を出す
   (どれになるかは実行ごとに変わる)。こちらは 1 つずつ出す。
3. `&&` / `||` の被演算子の中にある文 (`$x || do { ... }`、`$c || grep { ... } @l` など)。

Devel::Cover 自身の動作が数に入るもの:

4. `@INC` フックや `bool` の overload など、Devel::Cover が自分のモジュールを読む・値を調べる
   ことで余分に呼ばれる sub。こちらは素の perl と同じ回数になる。

こちらの制限:

5. cwd を変えてから相対パスで読んだファイルは、起動時か終了時の cwd から見つかる場合だけ報告する。
6. `-I` で足したプロジェクト外のディレクトリは対象外になる (1.52 は素の `@INC` だけを対象外にする)。
7. **Devel::Cover が書いた cover_db と混ぜられない。** structure の番号づけが違うので、
   db は LibPerlRs::Cover だけで使うこと。

## 未対応

- branch / condition / pod / time。branch と condition は、条件式のテキスト (Deparse) を
  structure に入れる必要がある。`.units` に無い sub が出たときだけ Perl 側の Deparse を呼ぶ形に
  できる見込みだが、未着手。
- `-select` / `-ignore` / `-dir` / `-merge 0` / `-summary`。指定すると警告して無視する。
- スレッド、非スレッド perl、5.42 以外の perl、Linux 以外: 未確認。
- `require` したファイルのトップレベルの文 (1.52 も報告しない)。

## libperl-rs について気づいた点

0.4.7 で書いたときに生ポインタや自前の走査で補った箇所は、0.4.8 (hkoba/libperl-rs#37) の API に
置き換えた。置き換えの前後で、コーパス 124 本の DB ダンプは全て一致している。

- ex-nextstate (null 化された文) の判定: `(*op).op_targ` の直読み → `Op::nulled_opcode()`。
- `s///e` の置換コード: `PMOP` へのキャスト → `Op::walk()` (置換コードの木にも入る)。
  op 木の走査用のスタックも不要になった。
- INIT / END ブロックと再定義前の sub の保持: `*mut CV` と `sv_refcnt_inc` → `Cv::refcnt_inc()`。
- pad の中の無名 sub の走査: `Cv::inner_cvs` の自前の再帰 → `CvWalker::visit_tree`。
  `CvNode::depth` で「名前付き sub か main の直下かどうか」が分かる。
- 文の op を COP として読む箇所: `Cop::from_raw_unchecked` (unsafe) → `Op::as_cop`。0.4.9
  (hkoba/libperl-rs#41) で `as_cop` が op の種類だけで判定するようになり、全 op に対して呼んでも
  `op_class` のコストがかからない。ex-nextstate も COP として返るので、文の判定もこれ 1 つで済む。

残っている自前の部分:

- 起点 (main、特殊ブロック、名前付き sub) からの走査は `CvWalker::walk_tree_from`
  (hkoba/libperl-rs#44) に任せている。起点は自分で組み立てる: 実行済みで perl が手放した
  INIT / END ブロックと再定義される前の sub (どちらも自前で保持している) を足し、名前付き sub は
  ファイル・行・名前順に並べる。`*foo = sub {...}` のクロージャ (pad にある原型と stash にある
  複製が同じ op 木を共有する) を名前付き sub の側に 1 度だけ出す処理は walker が行う。
  自前で残っているのは、同じ op 木 (`CvROOT`) を 2 度報告しないための集合だけ (同じ `sub {...}`
  から作られた複数のクロージャは別の CV で、walker は CV で見分けるため)。
  **この API は未リリース** で、`Cargo.toml` の `[patch.crates-io]` でブランチ
  `gh-44-walk-tree-from` を参照している。リリース後は `[patch]` を外して版を上げること。
- `-Iblib/lib -Iblib/arch` では XSLoader が .so を見つけられず DynaLoader に落ち、
  起動が約 6ms 遅くなる。計測は install 後の配置で行うこと。

## 再現

```sh
# Devel::Cover のテスト用スクリプトでの突き合わせ (CORPUS/tests/ に Devel::Cover の tests/ を置く)
zsh ../tools/diff-corpus.zsh CORPUS WORK

# 実プロジェクト
HARNESS_PERL_SWITCHES="-MDevel::Cover=-db,/tmp/dc,-coverage,statement,subroutine" prove -l -r t
HARNESS_PERL_SWITCHES="-MLibPerlRs::Cover=-db,/tmp/rs" prove -l -r t
perl ../tools/dump-db.pl /tmp/dc > dc.dump    # runs をマージするので、db のコピーに対して行う
perl ../tools/dump-db.pl /tmp/rs > rs.dump
diff dc.dump rs.dump
```
