set -e
cd "$1"; P="$(cygpath -m "$1")/out"
MT="-DCMAKE_POLICY_DEFAULT_CMP0091=NEW -DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded"
cmake -S leptonica -B bl -G "Visual Studio 17 2022" -A x64 $MT -DCMAKE_INSTALL_PREFIX="$P" -DBUILD_SHARED_LIBS=OFF -DSW_BUILD=OFF -DBUILD_PROG=OFF -DENABLE_ZLIB=OFF -DENABLE_PNG=OFF -DENABLE_GIF=OFF -DENABLE_JPEG=OFF -DENABLE_TIFF=OFF -DENABLE_WEBP=OFF -DENABLE_OPENJPEG=OFF
cmake --build bl --config Release --target install -- -m:6 -v:q -nologo
cmake -S tesseract -B bt -G "Visual Studio 17 2022" -A x64 $MT -DWIN32_MT_BUILD=ON -DCMAKE_PREFIX_PATH="$P" -DCMAKE_INSTALL_PREFIX="$P" -DBUILD_SHARED_LIBS=OFF -DSW_BUILD=OFF -DBUILD_TRAINING_TOOLS=OFF -DDISABLE_CURL=ON -DDISABLE_ARCHIVE=ON -DDISABLE_TIFF=ON -DDISABLED_LEGACY_ENGINE=ON -DOPENMP_BUILD=OFF -DINSTALL_CONFIGS=OFF
cmake --build bt --config Release --target tesseract -- -m:6 -v:q -nologo
# Los mensajes de error guardan la ruta de compilación: se cambia el nombre de usuario por otro igual de largo.
python -c 'import sys;u=sys.argv[2].encode();p=sys.argv[1];b=open(p,"rb").read();open(p,"wb").write(b.replace(b"\\Users\\"+u,b"\\Users\\"+b"x"*len(u)))' "$(find bt -name tesseract.exe | head -1)" "$USERNAME"
find bt -name tesseract.exe -exec ls -la {} \;
echo LISTO
