# switches.sh: a changed switch must rebuild (review A9), also in incremental builds, and cargo.sh must know every variable that the sources read.
here=$(cd "$(dirname "$0")/.." && pwd); t=$(mktemp -d); trap 'rm -rf $t' EXIT; bad=0
only_output="FILL_SO FILL_KEEP FILL_TRACE FILL_CHECK FOLLOW FILL_COST FILL_LOG FILL_TIMES FILL_DUMP FILL_REPEAT FILL_SHOW OPT_SHOW OPT_LOG"
known=" $(sed -n 's/^switches="\(.*\)"$/\1/p' $here/cargo.sh) $only_output "
for v in $(grep -rhoE '(env::var(_os)?|switch(_os)?|get)\("[A-Z_]+"' $here/{fill,opt,machine,plain,form,object}/src | cut -d'"' -f2 | sort -u); do
  case "$known" in *" $v "*) ;; *) echo "WRONG: cargo.sh does not know the variable $v"; bad=1;; esac
done
# The library of the package reads only two of them.
for v in $(grep -rhoE 'env::var(_os)?\([^)]*\)' $here/{fill,opt,machine,plain,form,object}/src | grep -vE '\((name|"FILL_LOG"|"FILL_CHECK")\)$'); do echo "WRONG: read without form::switch: $v"; bad=1; done
mkdir -p $t/p/src; cd $t/p
printf '[package]\nname = "p"\nversion = "0.0.0"\nedition = "2021"\n[profile.dev]\nopt-level = 2\ndebug = 1\n' >Cargo.toml
cat >src/main.rs <<'R'
#[inline(never)]
fn sum(v: &[u64]) -> u64 { v.iter().map(|x| x * 3).filter(|x| x % 5 != 1).sum() }
fn main() { println!("{}", sum(&std::env::args().map(|a| a.len() as u64).collect::<Vec<_>>()) > 0); }
R
code() { objdump -d --no-show-raw-insn --no-addresses $1 2>/dev/null | grep -A400 'sum.*>:$' | sed '1,/^$/!d' | sed 's/<.*>//; s/[0-9a-f]\{5,\}//g' | sha256sum | cut -c1-12; }
for kind in "" --release; do
  d=debug; [ -z "$kind" ] || d=release
  for o in 0 2; do OPT=$o LOG=$t/log CARGO_TARGET_DIR=$t/clean$o bash $here/cargo.sh build -q $kind; done
  zero=$(code $t/clean0/$d/p) two=$(code $t/clean2/$d/p); [ $zero != $two ] || { echo "WRONG: OPT changes nothing"; bad=1; }
  for o in 0 2 0; do
    OPT=$o LOG=$t/log CARGO_TARGET_DIR=$t/one bash $here/cargo.sh build -q $kind
    [ $(code $t/one/$d/p) = $([ $o = 0 ] && echo $zero || echo $two) ] && echo "OPT=$o ${kind:-incremental}: as from nothing" || { echo "WRONG: OPT=$o ${kind:-incremental} kept old code"; bad=1; }
    OPT=$o LOG=$t/log CARGO_TARGET_DIR=$t/one bash $here/cargo.sh build -v $kind 2>&1 | grep -q '^ *Fresh p ' || { echo "WRONG: built again without a change"; bad=1; }
  done
done
exit $bad
