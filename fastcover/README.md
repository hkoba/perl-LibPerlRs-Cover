# LibPerlRs::Cover — Devel::Cover と出力互換のカバレッジ収集を Rust で書く実験

libperl-rs 0.4.10 で書いた XS モジュール。
statement / subroutine / branch / condition (指定すれば pod と time も) のカバレッジを収集し、
Devel::Cover 1.52 の cover_db 形式で書き出す。レポートは Devel::Cover の `cover` コマンドを
そのまま使う。

```sh
perl Makefile.PL && make && make test
HARNESS_PERL_SWITCHES=-MLibPerlRs::Cover prove -l -r t   # 要 PERL5LIB か install
cover
```

`-coverage` で基準を選べる。既定は statement, subroutine, branch, condition。

```sh
perl -MLibPerlRs::Cover=-coverage,statement,subroutine ...   # 論理演算子のフックを入れない
perl -MLibPerlRs::Cover=-coverage,all ...                    # time と pod も取る
perl -MLibPerlRs::Cover=-coverage,statement,subroutine,pod-also_private-xx ...
```

pod には Pod::Coverage が要る (`all` では、入っていなければ黙って省く)。`pod-` の後ろは
Devel::Cover と同じく Pod::Coverage へのオプション。

## 結果 (2026-12-28, perl 5.42.3 thread-multi, Devel::Cover 1.52, Linux x86_64)

### 速度

Plack のテストスイート (154 ファイル、fork した子を含め 199 プロセス):

| | 時間 |
|---|---|
| 素の `prove -l -r t` | 20.7〜20.9s |
| Devel::Cover 1.52 (`-coverage statement,subroutine,branch,condition`) | 92.2s |
| LibPerlRs::Cover (既定: branch, condition 込み)、空の db から | 28.0s |
| 同、2 回目以降 (structure が db にある) | 23.3〜25.7s |
| LibPerlRs::Cover `-coverage statement,subroutine` | 22.5〜25.5s |
| LibPerlRs::Cover, `prove -j8`、空の db から / 2 回目以降 | 5.5s / 4.2s |
| Devel::Cover 1.52、上の 4 基準 + pod | 101s |
| LibPerlRs::Cover、上の 4 基準 + pod、空の db から | 32.5s |
| 同、2 回目以降 | 23.7〜24.1s |

スイート全体では、branch / condition を取る分は計測のばらつき (±1.5s) に埋もれる。
空の db からの 1 回目が遅いのは、まだ記録の無い sub に対して B::Deparse (pod を取るなら
Pod::Coverage も) を呼ぶため (下の「仕組み」)。2 回目以降は pod を取っても変わらない。

1 プロセスあたり (`/usr/bin/perl` を直接起動、15 回の最小値):

| | 素 | statement, subroutine | 既定 (+ branch, condition) | Devel::Cover 1.52 (同じ 4 基準) |
|---|---|---|---|---|
| `t/Plack-Request/params.t` | 76ms | 88ms | 88ms | 296ms |
| 同、空の db から (B::Deparse を呼ぶ) | | | 177ms | |
| `bench/hot.pl` (文 355 万回、`\|\|` 200 万回、`?:` 225 万回) | 229ms | 259ms | 391ms | 2505ms |

`bench/hot.pl` に `-coverage all` (time も取る) を付けると 500ms。

params.t での上乗せ 12ms のうち、INIT 時の処理が約 1.8ms、END 時の走査と書き出しが約 4ms
(`LIBPERLRS_COVER_TIMING=1` で表示)。残りはロードと、`$^P` による最適化抑止・フックの分。

### Devel::Cover 1.52 との一致

比較は `tools/dump-db.pl` (Devel::Cover::DB で読み、ファイル・基準・行ごとに値を並べる) の
出力の diff。同じ行の中での文の順序は比べていない。

branch と condition は、結果の数 (true / false、`!l` / `l&&!r` / `l&&r` など) を全て並べ、
条件式のテキストと種類 (`or_3` など) も比べている。

- **Devel::Cover 自身のテスト用スクリプト 124 本** (開発版の `tests/`): 108 本で 4 基準とも完全一致。
  13 本は下の「既知の差」の 1〜5 で説明がつく。`anon_line` は 1.52 側の結果が実行ごとに変わる
  (既知の差 2)。`exec_die` は Devel::Cover の内部関数を差し替えて書き出しを失敗させる
  テストで、比較の対象にならない。`multiconcat` は 1.52 側が終了せず比較できない。
  branch / condition に差が出るのは 8 本で、既知の差 1 (`class` の 3 本)、4 (`inc_sub`)、
  5 (overload の 4 本) で説明がつく。
- **Plack**: 8623 行 (うち branch / condition は 846 行) のうち、説明のつかない差は無し。
  差が出るのは次の 4 種類。
  - `lib/Plack/Util.pm:145-148` — `eval {...} || do {...}` の中の文。1.52 は報告しない (既知の差 3)。
  - `lib/Plack/Util/Accessor.pm:2` の `BEGIN` の呼び出し回数。1.52 は 165、こちらは 139。
    同じブロックの文は 1.52 でも 139 回なので、1.52 側の数え違いと見ている (原因は未確認)。
  - `lib/HTTP/Server/PSGI.pm` の 21 行 (うち branch 4 行)。リクエストボディがヘッダと同じ read で
    届くかどうかで通る経路が変わる箇所で、プロセスの速さに左右される。合計は一致する
    (176 行の branch は 1.52 が 46 + 77、こちらが 6 + 117 で、どちらも 123)。
  - `t/Plack-Middleware/stacktrace/multiple_exceptions.t:12` の `""` の overload の呼び出し回数。
    1.52 は 17、こちらは 13 (既知の差 5: 1.52 は条件の値を自分でも調べる)。
- **pod** (Pod::Coverage 0.23、CountParents あり): 上の 4 基準に pod を足して比べた。
  - コーパス 124 本: 107 本で 5 基準とも完全一致。pod の行があるのは 16 本 (46 行) で、
    pod の値に差は無い。4 基準のときから増えた差は `delete_package` だけで、1.52 は
    pod を取ると `Symbol::delete_package` のあるこのスクリプトで空の db を書く
    (Devel::Cover の GH-313。開発版では直っている)。`pod` / `pod_nocp` / `uncoverable_pod`
    (`pod-also_private-xx`、`pod-nocp-...` のオプション付き) も一致する。
  - Plack: 8870 行のうち pod は 247 行で、全て一致。全体の差は上の `Util.pm`、`Accessor.pm`、
    `multiple_exceptions.t` の 3 種類だけ。
  - 1.52 は pod を取るとき、文が 1 つも無いファイルでも sub があれば報告する
    (コーパスの `final_op`)。これも合わせてある。
- `prove -j8` での結果は、直列実行と比べて `lib/Plack/App/WrapCGI.pm` の 7 行だけが違う。
  子プロセスの終了を待つ間のループで、回数が負荷に左右される箇所。
- `cover` の text / html レポートは、この DB からそのまま生成できる (Sereal と JSON の両形式)。
  branch / condition を含む text レポートは、小さな例で 1.52 の DB からのものと一字一句同じ。

## 仕組み

- **実行時**: `PpHook` で `pp_nextstate` を差し替え、op アドレスをキーにした表を 1 つ増やすだけ。
  ファイルの選別は実行時には行わない。`OpFreeHook` で、解放された op のカウントを 0 に戻す
  (同じアドレスに別の文がコンパイルされても混ざらない)。
  `pp_padrange` (複数の `my` 文を 1 op にまとめる最適化で飛ばされる文を数える) と
  `pp_exec` (exec の前に書き出す) もフックする。
- **実行時 (branch / condition)**: `cond_expr` と `and` / `or` / `dor` / `xor` / `andassign` /
  `orassign` / `dorassign` の pp を差し替える。Devel::Cover 1.52 の `cover_cond` / `cover_logop` /
  `get_condition` と同じ数え方で、op アドレスをキーにした表に「条件配列」(短絡した、右辺が真、
  右辺が偽、…) を持つ。右辺の値は、右辺の次に実行される op の `op_ppaddr` を一時的に差し替えて
  読む (1.52 と同じ方法)。1.52 と違うのは左辺の読み方で、値をもう一度調べるのではなく、
  元の pp が返した「次の op」が `op_other` かどうかで判定する。`bool` の overload や tie された
  変数を余分に呼ばない (開発版の Devel::Cover と同じ考え方)。
- **実行時 (time)**: `-coverage time` のときだけ、`pp_nextstate` のフックで時刻を読み、
  前の文から今の文までの時間を前の文に足す。
- **INIT 時**: INIT / END ブロックと、対象ファイルの名前付き sub を `Cv::refcnt_inc` で
  参照を持って覚えておく (perl は INIT / END を実行後にリストから外して解放する。名前付き sub は
  実行中に再定義・削除されても報告できるように)。
- **END 時**: main、BEGIN / CHECK / INIT / END、全ての名前付き sub とその pad の中の無名 sub を
  `CvWalker::walk_tree_from` でたどり、`Op::walk` で op 木から文を拾って表を引く。
  Devel::Cover が B と B::Deparse で行う部分。
- **書き出し**: `runs/<id>/cover.14` と `structure/<digest>` を、Devel::Cover::DB::IO と同じ規則で
  選んだ形式 (Sereal があれば Sereal、無ければ JSON) で書く。エンコーダと MD5 は自前。
- **branch / condition のテキスト**: Devel::Cover は、B::Deparse のメソッドをいくつか差し替えて
  sub を逆コンパイルし、`if (...) {...}` と印字される op を branch、`A && B` と印字される op を
  condition として、被演算子を Deparse した結果をテキストにする。どの op がどちらになるかは
  Deparse の文脈 (優先順位、文か式か) で決まるので、同じことを言うには同じように Deparse に
  聞くしかない。`LibPerlRs::Cover::Deparse` は Devel::Cover.pm のその部分を、数える処理を除いて
  写したもの。「どの op が、どの文の位置で、どんなテキストの branch / condition か」だけを返す。
  これを呼ぶのは、db にまだ記録の無い sub に出会ったプロセスだけ。記録があれば B も B::Deparse も
  読み込まない。その間は数えるのを止める (プログラムの `@INC` フックなどが余分に呼ばれたことに
  ならないように)。
- **structure の共有**: カウントは配列の位置で対応づけられるので、同じファイルを報告する
  全プロセスが位置について合意する必要がある。Devel::Cover は毎プロセス、全 structure ファイルを
  読み戻す。ここでは structure の隣に `<digest>.units` (sub ごとの文の行番号の一覧、テキスト) を置き、
  flock した上で自分の sub を探し、無いものだけ追記する。structure ファイルを書くのは
  追記があったときだけ。`cover` は名前にドットのあるファイルを読まない。
  `.units` には sub ごとの branch / condition も入る: op の位置 (`Op::walk` での順番) と種類、
  行、テキスト。2 回目以降のプロセスは、op 木を同じ順にたどって op を見つけ、表を引く。
- **pod**: Devel::Cover と同じく、sub ごとに Pod::Coverage (あれば Pod::Coverage::CountParents) に
  「そのパッケージで文書化されているか」を聞く。`LibPerlRs::Cover::Pod` は Devel::Cover.pm の
  `get_cover` のその部分を写したもの。答えは `.units` に sub ごとに記録するので、Pod::Coverage を
  読み込むのも、db にまだ記録の無い sub に出会ったプロセスだけ (1.52 は毎プロセス、対象の
  全パッケージについて聞く)。

## Devel::Cover 1.52 との既知の差

1.52 の方が拾わないもの (いずれも Devel::Cover の開発版では報告される):

1. `class` 機能の `method`、`my sub` の中の文。
2. 同じ行にある複数の無名 sub。1.52 は 1 つにまとめ、どれか 1 つの回数を出す
   (どれになるかは実行ごとに変わる)。こちらは 1 つずつ出す。
3. `&&` / `||` の被演算子の中にある文 (`$x || do { ... }`、`$c || grep { ... } @l` など)。

Devel::Cover 自身の動作が数に入るもの:

4. `@INC` フックや `bool` の overload など、Devel::Cover が自分のモジュールを読む・値を調べる
   ことで余分に呼ばれる sub。こちらは素の perl と同じ回数になる。

5. 条件の値を調べるための `bool` (や、その代わりになる `""`) の overload の呼び出し。1.52 は
   `&&` などの被演算子の真偽を自分でも調べるので、overload が余分に呼ばれる。`bool` を持たず
   `fallback => 0` のクラスでは、プログラムが落ちる (コーパスの `cond_overload`)。
   こちらは素の perl と同じ回数しか呼ばない。その代わり、**overload を持つオブジェクトが
   `&&` / `||` / `//` の右辺の値で、その値が真偽を調べられずに渡されるだけのとき
   (`my $x = $a || $obj` など) は、真として数える** (開発版の Devel::Cover と同じ扱い)。
   右辺の値を次の op が調べるとき (`if ($a || $obj)`) は、その結果を使うので正確。

こちらの制限:

6. cwd を変えてから相対パスで読んだファイルは、起動時か終了時の cwd から見つかる場合だけ報告する。
7. `-I` で足したプロジェクト外のディレクトリは対象外になる (1.52 は素の `@INC` だけを対象外にする)。
8. **Devel::Cover が書いた cover_db と混ぜられない。** structure の番号づけが違うので、
   db は LibPerlRs::Cover だけで使うこと。
9. 1 つの db は、branch / condition を取る実行だけ、または取らない実行だけで使う。
   混ぜるとエラーにして書き出さない (取らない実行が登録した sub に、後から branch を
   足す場所が無いため)。pod も同じで、pod のオプション (`pod-also_private-xx` など) が
   違う実行も混ぜられない。
10. `#line` で別のファイルに置かれた branch / condition は、その sub の文がそのファイルに
    1 つも無い場合は報告しない。
11. pod の結果は、ファイルの内容 (digest) が同じ間は db に記録したものを使い続ける。
    pod が別のファイルにある場合 (`pod_from`、親クラスの pod を数える CountParents) は、
    そのファイルだけを書き換えても db を作り直すまで反映されない。
12. time は、文から次の文までの時間をそのまま足す。1.52 は対象外のファイルに入っている間の
    時間を除くが、こちらは除かない (対象外のコードの中の文に付き、報告されないだけ)。

## 未対応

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

branch / condition で `libperl_sys` を直接使っていた箇所は、0.4.10 (hkoba/libperl-rs#46) の API に
置き換えた。置き換えの前後で、コーパス 124 本の DB ダンプ (pod 込みの 5 基準) は全て一致している。

- op 1 つだけの pp の差し替え: `(*op).op_ppaddr` → `Op::set_ppaddr` (前の値を返す) と
  `PpHook::current` (`PL_ppaddr[type]` の現在値)。
- `LOGOP` の `op_other`: キャストして直読み → `Op::other_unchecked()`。フックは自分が掛かった
  op の種類を知っているので、LOGOP かどうかの判定は省ける。
- スタック: `(*my_perl).Istack_sp` → `Perl::stack_top` / `stack_peek` / `set_stack_peek`。
- SV の真偽と種類: `SvTRUE` / `SvOK` / `SvROK` / `SvAMAGIC` / `SvGMAGICAL` / `boolSV` →
  `Sv::is_true` / `is_ok` / `is_rok` / `has_amagic` / `is_gmagical`、`Perl::bool_sv`。
- コンテキスト: `Perl_gimme_V` と `OPf_WANT` → `Perl::gimme()` / `Op::want()` と `Want`。
- exec のフックから Perl 側の書き出し処理を呼ぶ: `Perl_eval_pv` → `Perl::call_pv`。

`other_unchecked` と `set_stack_peek` は hkoba/libperl-rs#49 で入った (0.4.10 の後、未リリース。
`Cargo.toml` の `[patch.crates-io]` で master のコミットを指している)。これで `src/lib.rs` から
`libperl_sys` の直接呼び出しは無くなり、`libperl-sys` への依存も外した。

- xor は両方の被演算子がスタックにあり、左辺 (先頭の 1 つ下) が `bool` の overload を持つときは
  その値も真偽値に差し替える。`set_stack_peek(1, sv)` は 5.40 以降では `rpp_replace_at_NN` を
  通るので、参照カウント付きのスタック (`PERL_RC_STACK`) の perl でも正しい。
- 0.4.10 の `Op::other(&perl)` と比べると、`bench/hot.pl` (`||` と `?:` を計 425 万回) は
  中央値で 400ms → 391ms (交互に 32 回ずつ計測、範囲は 393〜415ms と 383〜406ms)。

残っている点:

- 「未登録の sub の一覧を返す → Perl 側で Deparse → 結果を渡して呼び直す」という往復は、
  `call_pv` で Rust から直接呼ぶ形に直せるが、まだそのままにしている。

残っている自前の部分:

- 起点 (main、特殊ブロック、名前付き sub) からの走査は `CvWalker::walk_tree_from`
  (0.4.10、hkoba/libperl-rs#44) に任せている。起点は自分で組み立てる: 実行済みで perl が手放した
  INIT / END ブロックと再定義される前の sub (どちらも自前で保持している) を足し、名前付き sub は
  ファイル・行・名前順に並べる。`*foo = sub {...}` のクロージャ (pad にある原型と stash にある
  複製が同じ op 木を共有する) を名前付き sub の側に 1 度だけ出す処理は walker が行う。
  自前で残っているのは、同じ op 木 (`CvROOT`) を 2 度報告しないための集合だけ (同じ `sub {...}`
  から作られた複数のクロージャは別の CV で、walker は CV で見分けるため)。
- `-Iblib/lib -Iblib/arch` では XSLoader が .so を見つけられず DynaLoader に落ち、
  起動が約 6ms 遅くなる。計測は install 後の配置で行うこと。

## 再現

```sh
# Devel::Cover のテスト用スクリプトでの突き合わせ (CORPUS/tests/ に Devel::Cover の tests/ を置く)。
# statement, subroutine, branch, condition を比べる
zsh ../tools/diff-corpus.zsh CORPUS WORK
# pod も比べる
COVERAGE=statement,subroutine,branch,condition,pod zsh ../tools/diff-corpus.zsh CORPUS WORK

# 実プロジェクト
HARNESS_PERL_SWITCHES="-MDevel::Cover=-db,/tmp/dc,-coverage,statement,subroutine,branch,condition" prove -l -r t
HARNESS_PERL_SWITCHES="-MLibPerlRs::Cover=-db,/tmp/rs" prove -l -r t
perl ../tools/dump-db.pl /tmp/dc > dc.dump    # runs をマージするので、db のコピーに対して行う
perl ../tools/dump-db.pl /tmp/rs > rs.dump
diff dc.dump rs.dump
```
