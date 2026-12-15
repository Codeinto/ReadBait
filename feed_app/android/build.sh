#!/bin/bash
# Builds readbait.apk without Android Studio.
#
# Two ways to get the native toolchain:
#  * ANDROID_NDK set (an NDK from sdkmanager): its clang links everything.
#  * no NDK (the cloud: dl.google.com is blocked there): ndk/ stands in for it,
#    our own crt objects, a stub unwinder (the app is built with panic=abort) and
#    stub libc/libm/libdl/liblog/libandroid made from ndk/symbols.txt (link-time
#    only: the phone's real libraries are used at run time).
#      apt install clang lld llvm aapt zipalign apksigner android-sdk-platform-23
#                  libc6-dev-arm64-cross dalvik-exchange
# Java / packaging tools: build-tools from ANDROID_SDK_ROOT when there, else apt's.
#
# Env: ABIS       arm64-v8a (phones, default), x86_64 (the emulator), or both: "arm64-v8a x86_64"
#      DATA_ROOT  folder with feed_app/data, cards_proto/out, convert_bench/out/rust/auto
#                 (default: the ReadBait folder);
#      KEYSTORE   signing key (default: ../../android/readbait.keystore, created if missing;
#                 keep it: an update signed with another key will not install over the app);
#      OUT_APK    where the APK goes (default: target/apk/readbait.apk).
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)              # ReadBait
DATA_ROOT=${DATA_ROOT:-$ROOT}
KEYSTORE=${KEYSTORE:-$ROOT/android/readbait.keystore}
ABIS=${ABIS:-arm64-v8a}
OUT=$HERE/target/apk
JOBS=${JOBS:-4}
VERSION_CODE=${VERSION_CODE:-$(date +%s | awk '{print int($1/60)}')}
VERSION_NAME=${VERSION_NAME:-0.1.$VERSION_CODE}
# defaults: the tools in ~/Android (android/env.sh); the environment overrides them
SDK=${ANDROID_SDK_ROOT:-$( [ -d "$HOME/Android/Sdk" ] && echo "$HOME/Android/Sdk" || true )}
NDK=${ANDROID_NDK:-$( [ -n "$SDK" ] && ls -d "$SDK"/ndk/* 2>/dev/null | sort -V | tail -1 || true )}
if ! command -v javac >/dev/null && [ -x "${JAVA_HOME:-$HOME/Android/jdk}/bin/javac" ]; then
    export PATH="${JAVA_HOME:-$HOME/Android/jdk}/bin:$PATH"
fi
BT=$( [ -n "$SDK" ] && ls -d "$SDK"/build-tools/* 2>/dev/null | sort -V | tail -1 || true)
if [ -n "$BT" ]; then
    AAPT=$BT/aapt; ZIPALIGN=$BT/zipalign; APKSIGNER=$BT/apksigner; D8=$BT/d8
    PLATFORM=${PLATFORM:-$(ls -d "$SDK"/platforms/android-* | sort -V | tail -1)/android.jar}
else
    AAPT=aapt; ZIPALIGN=zipalign; APKSIGNER=apksigner; D8=
    PLATFORM=${PLATFORM:-/usr/lib/android-sdk/platforms/android-23/android.jar}
fi
triple() { case $1 in arm64-v8a) echo aarch64-linux-android;; x86_64) echo x86_64-linux-android;; *) echo "unknown ABI $1" >&2; exit 1;; esac; }
pdfium() { case $1 in arm64-v8a) echo "$ROOT/convert_bench/third_party/pdfium-android/lib/libpdfium.so";; x86_64) echo "$ROOT/convert_bench/third_party/pdfium-android-x64/lib/libpdfium.so";; esac; }
export RB_STAMP="$VERSION_NAME"
rm -rf "$OUT"; mkdir -p "$OUT/assets"

# ---------------------------------------------------------------- 1. toolchain per ABI
toolchain() { # sets the cargo / cc env for target $1 (a triple)
    local T=$1 V=${T//-/_}; local U=${V^^}
    if [ -n "$NDK" ]; then
        local BIN=$NDK/toolchains/llvm/prebuilt/linux-x86_64/bin
        export CARGO_TARGET_${U}_LINKER=$BIN/${T}28-clang
        export CC_${V}=$BIN/${T}28-clang AR_${V}=$BIN/llvm-ar
        export CARGO_TARGET_${U}_RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384"
        STRIP=$BIN/llvm-strip
        return
    fi
    STRIP=llvm-strip
    local S=$HERE/target/ndk/$T; mkdir -p "$S/lib"
    local CCA="clang --target=$T -O2 -fPIC -ffreestanding"
    $CCA -c "$HERE/ndk/crtbegin_so.c" -o "$S/lib/crtbegin_so.o"
    $CCA -c "$HERE/ndk/crtbegin_dynamic.c" -o "$S/lib/crtbegin_dynamic.o"
    echo > "$S/empty.c"
    $CCA -c "$S/empty.c" -o "$S/lib/crtend_so.o"
    cp "$S/lib/crtend_so.o" "$S/lib/crtend_android.o"
    $CCA -c "$HERE/ndk/unwind_stub.c" -o "$S/unwind_stub.o"
    rm -f "$S/lib/libunwind.a"; llvm-ar rcs "$S/lib/libunwind.a" "$S/unwind_stub.o"
    python3 - "$HERE/ndk/symbols.txt" "$S" "$T" <<'EOF2'
import re, subprocess, sys
syms = [s for s in open(sys.argv[1]).read().split() if not s.startswith('ZSTD_trace')]  # weak in zstd
ndk, t = sys.argv[2], sys.argv[3]
math = set('atan2 atan2f cos exp2f expf hypot hypotf log log10 log2 log2f pow powf sin sincos sincosf sinf tan tanf'.split())
libs = {'android': [], 'log': [], 'm': [], 'dl': [], 'c': []}
for s in syms:
    if re.match(r'A[A-Z][A-Za-z]+_', s): libs['android'].append(s)
    elif s.startswith('__android_log'): libs['log'].append(s)
    elif s in math: libs['m'].append(s)
    elif s in ('dladdr', 'dlclose', 'dlerror', 'dlopen', 'dlsym'): libs['dl'].append(s)
    else: libs['c'].append(s)
for l, ss in libs.items():
    src = ''.join(f'char {s}[8];\n' if s == 'environ' else f'void {s}(void){{}}\n' for s in ss)
    open(f'{ndk}/stub_{l}.c', 'w').write(src)
    subprocess.check_call(['clang', f'--target={t}', '-shared', '-nostdlib', '-fno-builtin', '-w',
                           f'{ndk}/stub_{l}.c', '-fuse-ld=lld', f'-Wl,-soname,lib{l}.so', '-o', f'{ndk}/lib/lib{l}.so'])
EOF2
    cat > "$S/android-clang" <<EOF2
#!/bin/bash
# linker for rustc: clang + lld against the stand-in sysroot
shared=0
for a in "\$@"; do [ "\$a" = "-shared" ] && shared=1; done
L=$S/lib
out=; prev=
for a in "\$@"; do [ "\$prev" = "-o" ] && out=\$a; prev=\$a; done
if [ \$shared = 1 ]; then pre=(\$L/crtbegin_so.o); post=(\$L/crtend_so.o -Wl,-soname,\$(basename "\$out"))
else pre=(\$L/crtbegin_dynamic.o); post=(\$L/crtend_android.o -Wl,-dynamic-linker,/system/bin/linker64 -pie); fi
exec clang --target=$T -fuse-ld=lld -nostdlib -L\$L "\${pre[@]}" "\$@" -lc -lm -ldl "\${post[@]}" -Wl,-z,max-page-size=16384
EOF2
    chmod +x "$S/android-clang"
    export CARGO_TARGET_${U}_LINKER=$S/android-clang
    export CC_${V}="clang --target=${T}28" AR_${V}=llvm-ar
    # zstd (cards_proto) is C: glibc's headers stand in for bionic's
    local INC=/usr/aarch64-linux-gnu/include
    [ "$T" = x86_64-linux-android ] && INC="/usr/include/x86_64-linux-gnu -isystem /usr/include"
    export CFLAGS_${V}="-isystem $INC -U_FORTIFY_SOURCE -D_FORTIFY_SOURCE=0 -fno-stack-protector"
}

# ---------------------------------------------------------------- 2. native code per ABI
for ABI in $ABIS; do
    T=$(triple "$ABI")
    toolchain "$T"
    LIB=$OUT/lib/$ABI; mkdir -p "$LIB"
    (cd "$HERE" && nice -n 19 cargo build --release --target $T -j "$JOBS")
    cp "$HERE/target/$T/release/libreadbait.so" "$LIB/"
    for m in "$ROOT"/feed_app/mods/order/*/; do
        [ -f "$m/Cargo.toml" ] || continue
        name=$(basename "$m")
        (cd "$m" && nice -n 19 cargo build --release --target $T -j "$JOBS")
        cp "$m/target/$T/release/lib$name.so" "$LIB/libord_$name.so"
    done
    for m in "$ROOT"/feed_app/mods/compress/*/; do
        [ -f "$m/Cargo.toml" ] || continue
        name=$(basename "$m")
        (cd "$m" && nice -n 19 cargo build --release --target $T -j "$JOBS")
        cp "$m/target/$T/release/lib$name.so" "$LIB/libcmp_$name.so"
    done
    # the converter + background OCR (`rb-convert ocr ...`) for adding files on the phone
    (cd "$ROOT/convert_bench/rust" && nice -n 19 cargo build --release --target $T -j "$JOBS" --no-default-features --bin rb-convert)
    cp "$ROOT/convert_bench/rust/target/$T/release/rb-convert" "$LIB/librb_convert.so"
    # «Слово дня» topic search binary
    (cd "$ROOT/feed_app/mods/topic" && nice -n 19 cargo build --release --target $T -j "$JOBS" --bin rb_topic)
    cp "$ROOT/feed_app/mods/topic/target/$T/release/rb_topic" "$LIB/librb_topic.so"
    cp "$(pdfium "$ABI")" "$LIB/"
    $STRIP "$LIB"/*.so
    if [ -z "$NDK" ]; then
        # every libc/libandroid symbol the code needs must be in ndk/symbols.txt (the stubs), or it fails on the phone
        missing=$(for f in $(ls "$LIB"/*.so | grep -v libpdfium); do llvm-nm -D --undefined-only "$f" | awk '{print $NF}'; done | sort -u | grep -v '^ZSTD_trace' | comm -23 - <(sort -u "$HERE/ndk/symbols.txt"))
        if [ -n "$missing" ]; then echo "add to ndk/symbols.txt and rebuild: $missing" >&2; exit 1; fi
    fi
done

# ---------------------------------------------------------------- 3. library
# data.tar: texts, cards and settings, unpacked on the phone (the cutter writes next to them).
# Read-only data stays in the APK, uncompressed, and is read in place (unpacking it
# would keep every byte twice): img/<source>/<file> (each source gets images.lst
# instead), dict/*.bin, squeeze/*.bin. Only the single active cut in cards_proto/out
# goes along; the phone cuts other sizes itself and replaces it in place.
python3 - "$DATA_ROOT" "$OUT/assets" <<'EOF'
import io, os, shutil, sys, tarfile
root, assets = sys.argv[1], sys.argv[2]
out = os.path.join(assets, 'data.tar')
p = lambda *a: os.path.join(root, *a)
# The test library (the computer's books: their texts, cards, images) stays out of the
# APK: the phone starts empty and books come from the system file picker.
# SHIP_LIBRARY=1 puts it in again (for trying the app on a ready library).
ship_library = os.environ.get('SHIP_LIBRARY') == '1'
items = [('feed_app/data/settings.json', 'feed_app/data/settings.json')]
if os.path.isdir(p('ocr/models')):
    items.append(('ocr/models', 'feed_app/data/ocr_models'))
if os.path.isfile(p('feed_app/data/topic/dict.graph')):
    items.append(('feed_app/data/topic/dict.graph', 'feed_app/data/topic/dict.graph'))
# only the built *.bin files the app reads (the sources next to them, such as an empty
# dict/ru_en.tsv, stay out), and no empty file
keep_bin = lambda d, names: [n for n in names if not (n.endswith('.bin') and os.path.getsize(os.path.join(d, n)) > 0)]
for name, dst in [('dict', 'dict'), ('squeeze', 'squeeze')]:
    if os.path.isdir(p('feed_app/data', name)):
        shutil.copytree(p('feed_app/data', name), os.path.join(assets, dst), ignore=keep_bin)
texts = p('convert_bench/out/rust/auto')
with tarfile.open(out, 'w', format=tarfile.PAX_FORMAT) as t:
    for src, dst in items:
        if os.path.exists(p(src)):
            t.add(p(src), dst)
    for name in (sorted(os.listdir(texts)) if ship_library else []):
        d = os.path.join(texts, name)
        if not os.path.isdir(d):
            continue
        imgs = os.path.join(d, 'images')
        t.add(d, f'texts/{name}', filter=lambda m: None if '/images' in m.name[len(f'texts/{name}'):] else m)
        files = sorted(os.listdir(imgs)) if os.path.isdir(imgs) else []
        if files:
            shutil.copytree(imgs, os.path.join(assets, 'img', name))
            lst = ('\n'.join(files) + '\n').encode()
            ti = tarfile.TarInfo(f'texts/{name}/images.lst'); ti.size = len(lst)
            t.addfile(ti, io.BytesIO(lst))
print('data.tar', os.path.getsize(out) // 2**20, 'MB')
EOF

# the reveal's sounds (feed_app/sfx/make.py), made here, stored uncompressed for SoundPool
python3 -I "$HERE/../sfx/make.py" "$OUT/assets/sfx"

# ---------------------------------------------------------------- 4. Java (system file picker, clipboard)
rm -rf "$OUT/java"; mkdir -p "$OUT/java"
javac -source 8 -target 8 -nowarn -Xlint:-options -bootclasspath "$PLATFORM" -d "$OUT/java" $(find "$HERE/java" -name '*.java')
if [ -n "$D8" ]; then
    "$D8" --min-api 28 --lib "$PLATFORM" --output "$OUT" $(find "$OUT/java" -name '*.class')
else
    dalvik-exchange --dex --output="$OUT/classes.dex" "$OUT/java"
fi

# ---------------------------------------------------------------- 5. APK
sed -e "s/VERSION_CODE/$VERSION_CODE/" -e "s/VERSION_NAME/$VERSION_NAME/" "$HERE/AndroidManifest.xml" > "$OUT/AndroidManifest.xml"
"$AAPT" package -f -0 bin -0 wav -0 png -0 jpg -0 jpeg -0 webp -0 gif -M "$OUT/AndroidManifest.xml" -S "$HERE/res" -A "$OUT/assets" -I "$PLATFORM" -F "$OUT/unsigned.apk"
(cd "$OUT" && "$AAPT" add unsigned.apk classes.dex lib/*/*.so >/dev/null)
"$ZIPALIGN" -p -f 4 "$OUT/unsigned.apk" "$OUT/aligned.apk"
if [ ! -f "$KEYSTORE" ]; then
    mkdir -p "$(dirname "$KEYSTORE")"
    keytool -genkeypair -keystore "$KEYSTORE" -storepass readbait -keypass readbait -alias readbait \
        -keyalg RSA -keysize 2048 -validity 20000 -dname "CN=Readbait" >/dev/null
fi
"$APKSIGNER" sign --v2-signing-enabled true --v3-signing-enabled true --ks "$KEYSTORE" --ks-pass pass:readbait --ks-key-alias readbait --out "$OUT/readbait.apk" "$OUT/aligned.apk"
"$APKSIGNER" verify "$OUT/readbait.apk"
if [ -n "${OUT_APK:-}" ]; then cp "$OUT/readbait.apk" "$OUT_APK"; fi
ls -la "$OUT/readbait.apk"
