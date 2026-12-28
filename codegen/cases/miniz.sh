cd "$(dirname "$0")/miniz" && rm -rf /tmp/miniz-t && LOG=/tmp/miniz.log CARGO_TARGET_DIR=/tmp/miniz-t timeout -k 5 100 bash ../../cargo.sh run -q --release
