//! Imports newlib provides with the same ABI. Every name here was checked
//! against newlib 4.4 built for AArch64.

// Only the addresses are used, so the signatures are irrelevant.
#[allow(clashing_extern_declarations)]
mod c {
    unsafe extern "C" {
        pub fn memchr();
        pub fn memcmp(a:*const core::ffi::c_void,b:*const core::ffi::c_void,n:usize)->i32;
        pub fn memcpy(dst:*mut core::ffi::c_void,src:*const core::ffi::c_void,n:usize)->*mut core::ffi::c_void;
        pub fn memmove(dst:*mut core::ffi::c_void,src:*const core::ffi::c_void,n:usize)->*mut core::ffi::c_void;
        pub fn memset(dst:*mut core::ffi::c_void,c:i32,n:usize)->*mut core::ffi::c_void;
        pub fn memrchr();
        pub fn memmem();
        pub fn mempcpy();
        pub fn strcasecmp();
        pub fn strncasecmp();
        pub fn strcasestr();
        pub fn strcat();
        pub fn strchr();
        pub fn strchrnul();
        pub fn strcmp();
        pub fn strcoll();
        pub fn strcpy();
        pub fn stpcpy();
        pub fn stpncpy();
        pub fn strcspn();
        pub fn strdup();
        pub fn strndup();
        pub fn strlcat();
        pub fn strlcpy();
        pub fn strlen(s:*const u8)->usize;
        pub fn strnlen();
        pub fn strncat();
        pub fn strncmp();
        pub fn strncpy();
        pub fn strpbrk();
        pub fn strrchr();
        pub fn strsep();
        pub fn strspn();
        pub fn strstr();
        pub fn strtok();
        pub fn strtok_r();
        pub fn strxfrm();
        pub fn bzero();
        pub fn bcmp(a:*const core::ffi::c_void,b:*const core::ffi::c_void,n:usize)->i32;
        pub fn bcopy();
        pub fn ffs();
        pub fn ffsl();
        pub fn ffsll();
        pub fn swab();
        pub fn isalnum();
        pub fn isalpha();
        pub fn isascii();
        pub fn isblank();
        pub fn iscntrl();
        pub fn isdigit();
        pub fn isgraph();
        pub fn islower();
        pub fn isprint();
        pub fn ispunct();
        pub fn isspace();
        pub fn isupper();
        pub fn isxdigit();
        pub fn tolower();
        pub fn toupper();
        pub fn toascii();
        pub fn iswalnum();
        pub fn iswalpha();
        pub fn iswblank();
        pub fn iswcntrl();
        pub fn iswdigit();
        pub fn iswgraph();
        pub fn iswlower();
        pub fn iswprint();
        pub fn iswpunct();
        pub fn iswspace();
        pub fn iswupper();
        pub fn iswxdigit();
        pub fn towlower();
        pub fn towupper();
        pub fn wctype();
        pub fn iswctype();
        pub fn wctrans();
        pub fn towctrans();
        pub fn wcslen();
        pub fn wcsnlen();
        pub fn wcscmp();
        pub fn wcsncmp();
        pub fn wcscpy();
        pub fn wcsncpy();
        pub fn wcscat();
        pub fn wcsncat();
        pub fn wcschr();
        pub fn wcsrchr();
        pub fn wcsstr();
        pub fn wcscoll();
        pub fn wcsxfrm();
        pub fn wmemchr();
        pub fn wmemcmp();
        pub fn wmemcpy();
        pub fn wmemmove();
        pub fn wmemset();
        pub fn mbrtowc();
        pub fn wcrtomb();
        pub fn mbsrtowcs();
        pub fn wcsrtombs();
        pub fn mbsnrtowcs();
        pub fn wcsnrtombs();
        pub fn mbrlen();
        pub fn mbsinit();
        pub fn btowc();
        pub fn wctob();
        pub fn mbtowc();
        pub fn wctomb();
        pub fn mbstowcs();
        pub fn wcstombs();
        pub fn mblen();
        pub fn malloc();
        pub fn calloc();
        pub fn realloc();
        pub fn free();
        pub fn memalign();
        pub fn aligned_alloc();
        pub fn malloc_usable_size();
        pub fn abs();
        pub fn labs();
        pub fn llabs();
        pub fn div();
        pub fn ldiv();
        pub fn lldiv();
        pub fn atoi();
        pub fn atol();
        pub fn atoll();
        pub fn atof();
        pub fn qsort();
        pub fn qsort_r();
        pub fn bsearch();
        pub fn rand();
        pub fn srand();
        pub fn rand_r();
        pub fn random();
        pub fn srandom();
        pub fn lrand48();
        pub fn drand48();
        pub fn srand48();
        pub fn mrand48();
        pub fn setjmp();
        pub fn longjmp();
        pub fn snprintf();
        pub fn sprintf();
        pub fn vsnprintf();
        pub fn vsprintf();
        pub fn asprintf();
        pub fn vasprintf();
        pub fn sscanf();
        pub fn vsscanf();
        pub fn printf();
        pub fn vprintf();
        pub fn fprintf();
        pub fn vfprintf();
        pub fn puts();
        pub fn putchar();
        pub fn fputs();
        pub fn fputc();
        pub fn putc();
        pub fn fwrite();
        pub fn fflush();
        pub fn fread();
        pub fn fclose();
        pub fn fseek();
        pub fn ftell();
        pub fn fseeko();
        pub fn ftello();
        pub fn fgets();
        pub fn fgetc();
        pub fn getc();
        pub fn ungetc();
        pub fn feof();
        pub fn ferror();
        pub fn clearerr();
        pub fn setvbuf();
        pub fn setbuf();
        pub fn rewind();
        pub fn fgetpos();
        pub fn fsetpos();
        pub fn fscanf();
        pub fn vfscanf();
        pub fn perror();
        pub fn strtold();
        pub fn roundl();
        pub fn llroundl();
        pub fn finitef();
        pub fn clock();
        pub fn localeconv();
        pub fn ungetwc();
        pub fn getwc();
        pub fn fputwc();
        pub fn getopt_long();
        pub fn tzset();
        pub fn getenv();
        pub fn strftime();
        pub fn strptime();
        pub fn mktime();
        pub fn difftime();
        pub fn gmtime_r();
        pub fn getopt();
        pub fn sin();
        pub fn sinf();
        pub fn cos();
        pub fn cosf();
        pub fn tan();
        pub fn tanf();
        pub fn asin();
        pub fn asinf();
        pub fn acos();
        pub fn acosf();
        pub fn atan();
        pub fn atanf();
        pub fn atan2();
        pub fn atan2f();
        pub fn sinh();
        pub fn sinhf();
        pub fn cosh();
        pub fn coshf();
        pub fn tanh();
        pub fn tanhf();
        pub fn asinh();
        pub fn asinhf();
        pub fn acosh();
        pub fn acoshf();
        pub fn atanh();
        pub fn atanhf();
        pub fn exp();
        pub fn expf();
        pub fn exp2();
        pub fn exp2f();
        pub fn expm1();
        pub fn expm1f();
        pub fn log();
        pub fn logf();
        pub fn log2();
        pub fn log2f();
        pub fn log10();
        pub fn log10f();
        pub fn log1p();
        pub fn log1pf();
        pub fn logb();
        pub fn logbf();
        pub fn ilogb();
        pub fn ilogbf();
        pub fn pow();
        pub fn powf();
        pub fn sqrt();
        pub fn sqrtf();
        pub fn cbrt();
        pub fn cbrtf();
        pub fn hypot();
        pub fn hypotf();
        pub fn ceil();
        pub fn ceilf();
        pub fn floor();
        pub fn floorf();
        pub fn round();
        pub fn roundf();
        pub fn trunc();
        pub fn truncf();
        pub fn rint();
        pub fn rintf();
        pub fn nearbyint();
        pub fn nearbyintf();
        pub fn lrint();
        pub fn lrintf();
        pub fn llrint();
        pub fn llrintf();
        pub fn lround();
        pub fn lroundf();
        pub fn llround();
        pub fn llroundf();
        pub fn fmod();
        pub fn fmodf();
        pub fn remainder();
        pub fn remainderf();
        pub fn remquo();
        pub fn remquof();
        pub fn modf();
        pub fn modff();
        pub fn frexp();
        pub fn frexpf();
        pub fn ldexp();
        pub fn ldexpf();
        pub fn scalbn();
        pub fn scalbnf();
        pub fn scalbln();
        pub fn scalblnf();
        pub fn copysign();
        pub fn copysignf();
        pub fn nan();
        pub fn nanf();
        pub fn nextafter();
        pub fn nextafterf();
        pub fn fdim();
        pub fn fdimf();
        pub fn fmax();
        pub fn fmaxf();
        pub fn fmin();
        pub fn fminf();
        pub fn fma();
        pub fn fmaf();
        pub fn erf();
        pub fn erff();
        pub fn erfc();
        pub fn erfcf();
        pub fn lgamma();
        pub fn lgammaf();
        pub fn tgamma();
        pub fn tgammaf();
        pub fn lgamma_r();
        pub fn lgammaf_r();
        pub fn sincos();
        pub fn sincosf();
        pub fn exp10();
        pub fn exp10f();
        pub fn __fpclassifyd();
        pub fn __fpclassifyf();
        pub fn __isinff();
        pub fn __isnanf();
        pub fn __signbitf();
    }
}

pub fn resolve(name: &str) -> Option<u64> {
    let f = match name {
        "memchr" => c::memchr as *const (),
        "memcmp" => c::memcmp as *const (),
        "memcpy" => c::memcpy as *const (),
        "memmove" => c::memmove as *const (),
        "memset" => c::memset as *const (),
        "memrchr" => c::memrchr as *const (),
        "memmem" => c::memmem as *const (),
        "mempcpy" => c::mempcpy as *const (),
        "strcasecmp" => c::strcasecmp as *const (),
        "strncasecmp" => c::strncasecmp as *const (),
        "strcasestr" => c::strcasestr as *const (),
        "strcat" => c::strcat as *const (),
        "strchr" => c::strchr as *const (),
        "strchrnul" => c::strchrnul as *const (),
        "strcmp" => c::strcmp as *const (),
        "strcoll" => c::strcoll as *const (),
        "strcpy" => c::strcpy as *const (),
        "stpcpy" => c::stpcpy as *const (),
        "stpncpy" => c::stpncpy as *const (),
        "strcspn" => c::strcspn as *const (),
        "strdup" => c::strdup as *const (),
        "strndup" => c::strndup as *const (),
        "strlcat" => c::strlcat as *const (),
        "strlcpy" => c::strlcpy as *const (),
        "strlen" => c::strlen as *const (),
        "strnlen" => c::strnlen as *const (),
        "strncat" => c::strncat as *const (),
        "strncmp" => c::strncmp as *const (),
        "strncpy" => c::strncpy as *const (),
        "strpbrk" => c::strpbrk as *const (),
        "strrchr" => c::strrchr as *const (),
        "strsep" => c::strsep as *const (),
        "strspn" => c::strspn as *const (),
        "strstr" => c::strstr as *const (),
        "strtok" => c::strtok as *const (),
        "strtok_r" => c::strtok_r as *const (),
        "strxfrm" => c::strxfrm as *const (),
        "bzero" => c::bzero as *const (),
        "bcmp" => c::bcmp as *const (),
        "bcopy" => c::bcopy as *const (),
        "ffs" => c::ffs as *const (),
        "ffsl" => c::ffsl as *const (),
        "ffsll" => c::ffsll as *const (),
        "swab" => c::swab as *const (),
        "isalnum" => c::isalnum as *const (),
        "isalpha" => c::isalpha as *const (),
        "isascii" => c::isascii as *const (),
        "isblank" => c::isblank as *const (),
        "iscntrl" => c::iscntrl as *const (),
        "isdigit" => c::isdigit as *const (),
        "isgraph" => c::isgraph as *const (),
        "islower" => c::islower as *const (),
        "isprint" => c::isprint as *const (),
        "ispunct" => c::ispunct as *const (),
        "isspace" => c::isspace as *const (),
        "isupper" => c::isupper as *const (),
        "isxdigit" => c::isxdigit as *const (),
        "tolower" => c::tolower as *const (),
        "toupper" => c::toupper as *const (),
        "toascii" => c::toascii as *const (),
        "iswalnum" => c::iswalnum as *const (),
        "iswalpha" => c::iswalpha as *const (),
        "iswblank" => c::iswblank as *const (),
        "iswcntrl" => c::iswcntrl as *const (),
        "iswdigit" => c::iswdigit as *const (),
        "iswgraph" => c::iswgraph as *const (),
        "iswlower" => c::iswlower as *const (),
        "iswprint" => c::iswprint as *const (),
        "iswpunct" => c::iswpunct as *const (),
        "iswspace" => c::iswspace as *const (),
        "iswupper" => c::iswupper as *const (),
        "iswxdigit" => c::iswxdigit as *const (),
        "towlower" => c::towlower as *const (),
        "towupper" => c::towupper as *const (),
        "wctype" => c::wctype as *const (),
        "iswctype" => c::iswctype as *const (),
        "wctrans" => c::wctrans as *const (),
        "towctrans" => c::towctrans as *const (),
        "wcslen" => c::wcslen as *const (),
        "wcsnlen" => c::wcsnlen as *const (),
        "wcscmp" => c::wcscmp as *const (),
        "wcsncmp" => c::wcsncmp as *const (),
        "wcscpy" => c::wcscpy as *const (),
        "wcsncpy" => c::wcsncpy as *const (),
        "wcscat" => c::wcscat as *const (),
        "wcsncat" => c::wcsncat as *const (),
        "wcschr" => c::wcschr as *const (),
        "wcsrchr" => c::wcsrchr as *const (),
        "wcsstr" => c::wcsstr as *const (),
        "wcscoll" => c::wcscoll as *const (),
        "wcsxfrm" => c::wcsxfrm as *const (),
        "wmemchr" => c::wmemchr as *const (),
        "wmemcmp" => c::wmemcmp as *const (),
        "wmemcpy" => c::wmemcpy as *const (),
        "wmemmove" => c::wmemmove as *const (),
        "wmemset" => c::wmemset as *const (),
        "mbrtowc" => c::mbrtowc as *const (),
        "wcrtomb" => c::wcrtomb as *const (),
        "mbsrtowcs" => c::mbsrtowcs as *const (),
        "wcsrtombs" => c::wcsrtombs as *const (),
        "mbsnrtowcs" => c::mbsnrtowcs as *const (),
        "wcsnrtombs" => c::wcsnrtombs as *const (),
        "mbrlen" => c::mbrlen as *const (),
        "mbsinit" => c::mbsinit as *const (),
        "btowc" => c::btowc as *const (),
        "wctob" => c::wctob as *const (),
        "mbtowc" => c::mbtowc as *const (),
        "wctomb" => c::wctomb as *const (),
        "mbstowcs" => c::mbstowcs as *const (),
        "wcstombs" => c::wcstombs as *const (),
        "mblen" => c::mblen as *const (),
        "malloc" => c::malloc as *const (),
        "calloc" => c::calloc as *const (),
        "realloc" => c::realloc as *const (),
        "free" => c::free as *const (),
        "memalign" => c::memalign as *const (),
        "aligned_alloc" => c::aligned_alloc as *const (),
        "malloc_usable_size" => c::malloc_usable_size as *const (),
        "abs" => c::abs as *const (),
        "labs" => c::labs as *const (),
        "llabs" => c::llabs as *const (),
        "div" => c::div as *const (),
        "ldiv" => c::ldiv as *const (),
        "lldiv" => c::lldiv as *const (),
        "atoi" => c::atoi as *const (),
        "atol" => c::atol as *const (),
        "atoll" => c::atoll as *const (),
        "atof" => c::atof as *const (),
        "qsort" => c::qsort as *const (),
        "qsort_r" => c::qsort_r as *const (),
        "bsearch" => c::bsearch as *const (),
        "rand" => c::rand as *const (),
        "srand" => c::srand as *const (),
        "rand_r" => c::rand_r as *const (),
        "random" => c::random as *const (),
        "srandom" => c::srandom as *const (),
        "lrand48" => c::lrand48 as *const (),
        "drand48" => c::drand48 as *const (),
        "srand48" => c::srand48 as *const (),
        "mrand48" => c::mrand48 as *const (),
        "setjmp" => c::setjmp as *const (),
        "longjmp" => c::longjmp as *const (),
        "snprintf" => c::snprintf as *const (),
        "sprintf" => c::sprintf as *const (),
        "vsnprintf" => c::vsnprintf as *const (),
        "vsprintf" => c::vsprintf as *const (),
        "asprintf" => c::asprintf as *const (),
        "vasprintf" => c::vasprintf as *const (),
        "sscanf" => c::sscanf as *const (),
        "vsscanf" => c::vsscanf as *const (),
        "printf" => c::printf as *const (),
        "vprintf" => c::vprintf as *const (),
        "fprintf" => c::fprintf as *const (),
        "vfprintf" => c::vfprintf as *const (),
        "puts" => c::puts as *const (),
        "putchar" => c::putchar as *const (),
        "fputs" => c::fputs as *const (),
        "fputc" => c::fputc as *const (),
        "putc" => c::putc as *const (),
        "fwrite" => c::fwrite as *const (),
        "fflush" => c::fflush as *const (),
        "fread" => c::fread as *const (),
        "fclose" => c::fclose as *const (),
        "fseek" => c::fseek as *const (),
        "ftell" => c::ftell as *const (),
        "fseeko" => c::fseeko as *const (),
        "ftello" => c::ftello as *const (),
        "fgets" => c::fgets as *const (),
        "fgetc" => c::fgetc as *const (),
        "getc" => c::getc as *const (),
        "ungetc" => c::ungetc as *const (),
        "feof" => c::feof as *const (),
        "ferror" => c::ferror as *const (),
        "clearerr" => c::clearerr as *const (),
        "setvbuf" => c::setvbuf as *const (),
        "setbuf" => c::setbuf as *const (),
        "rewind" => c::rewind as *const (),
        "fgetpos" => c::fgetpos as *const (),
        "fsetpos" => c::fsetpos as *const (),
        "fscanf" => c::fscanf as *const (),
        "vfscanf" => c::vfscanf as *const (),
        "perror" => c::perror as *const (),
        "strtold" => c::strtold as *const (),
        "roundl" => c::roundl as *const (),
        "llroundl" => c::llroundl as *const (),
        "finitef" => c::finitef as *const (),
        "clock" => c::clock as *const (),
        "localeconv" => c::localeconv as *const (),
        "ungetwc" => c::ungetwc as *const (),
        "getwc" => c::getwc as *const (),
        "fputwc" => c::fputwc as *const (),
        "getopt_long" => c::getopt_long as *const (),
        "tzset" => c::tzset as *const (),
        "getenv" => c::getenv as *const (),
        "strftime" => c::strftime as *const (),
        "strptime" => c::strptime as *const (),
        "mktime" => c::mktime as *const (),
        "difftime" => c::difftime as *const (),
        "gmtime_r" => c::gmtime_r as *const (),
        "getopt" => c::getopt as *const (),
        "sin" => c::sin as *const (),
        "sinf" => c::sinf as *const (),
        "cos" => c::cos as *const (),
        "cosf" => c::cosf as *const (),
        "tan" => c::tan as *const (),
        "tanf" => c::tanf as *const (),
        "asin" => c::asin as *const (),
        "asinf" => c::asinf as *const (),
        "acos" => c::acos as *const (),
        "acosf" => c::acosf as *const (),
        "atan" => c::atan as *const (),
        "atanf" => c::atanf as *const (),
        "atan2" => c::atan2 as *const (),
        "atan2f" => c::atan2f as *const (),
        "sinh" => c::sinh as *const (),
        "sinhf" => c::sinhf as *const (),
        "cosh" => c::cosh as *const (),
        "coshf" => c::coshf as *const (),
        "tanh" => c::tanh as *const (),
        "tanhf" => c::tanhf as *const (),
        "asinh" => c::asinh as *const (),
        "asinhf" => c::asinhf as *const (),
        "acosh" => c::acosh as *const (),
        "acoshf" => c::acoshf as *const (),
        "atanh" => c::atanh as *const (),
        "atanhf" => c::atanhf as *const (),
        "exp" => c::exp as *const (),
        "expf" => c::expf as *const (),
        "exp2" => c::exp2 as *const (),
        "exp2f" => c::exp2f as *const (),
        "expm1" => c::expm1 as *const (),
        "expm1f" => c::expm1f as *const (),
        "log" => c::log as *const (),
        "logf" => c::logf as *const (),
        "log2" => c::log2 as *const (),
        "log2f" => c::log2f as *const (),
        "log10" => c::log10 as *const (),
        "log10f" => c::log10f as *const (),
        "log1p" => c::log1p as *const (),
        "log1pf" => c::log1pf as *const (),
        "logb" => c::logb as *const (),
        "logbf" => c::logbf as *const (),
        "ilogb" => c::ilogb as *const (),
        "ilogbf" => c::ilogbf as *const (),
        "pow" => c::pow as *const (),
        "powf" => c::powf as *const (),
        "sqrt" => c::sqrt as *const (),
        "sqrtf" => c::sqrtf as *const (),
        "cbrt" => c::cbrt as *const (),
        "cbrtf" => c::cbrtf as *const (),
        "hypot" => c::hypot as *const (),
        "hypotf" => c::hypotf as *const (),
        "ceil" => c::ceil as *const (),
        "ceilf" => c::ceilf as *const (),
        "floor" => c::floor as *const (),
        "floorf" => c::floorf as *const (),
        "round" => c::round as *const (),
        "roundf" => c::roundf as *const (),
        "trunc" => c::trunc as *const (),
        "truncf" => c::truncf as *const (),
        "rint" => c::rint as *const (),
        "rintf" => c::rintf as *const (),
        "nearbyint" => c::nearbyint as *const (),
        "nearbyintf" => c::nearbyintf as *const (),
        "lrint" => c::lrint as *const (),
        "lrintf" => c::lrintf as *const (),
        "llrint" => c::llrint as *const (),
        "llrintf" => c::llrintf as *const (),
        "lround" => c::lround as *const (),
        "lroundf" => c::lroundf as *const (),
        "llround" => c::llround as *const (),
        "llroundf" => c::llroundf as *const (),
        "fmod" => c::fmod as *const (),
        "fmodf" => c::fmodf as *const (),
        "remainder" => c::remainder as *const (),
        "remainderf" => c::remainderf as *const (),
        "remquo" => c::remquo as *const (),
        "remquof" => c::remquof as *const (),
        "modf" => c::modf as *const (),
        "modff" => c::modff as *const (),
        "frexp" => c::frexp as *const (),
        "frexpf" => c::frexpf as *const (),
        "ldexp" => c::ldexp as *const (),
        "ldexpf" => c::ldexpf as *const (),
        "scalbn" => c::scalbn as *const (),
        "scalbnf" => c::scalbnf as *const (),
        "scalbln" => c::scalbln as *const (),
        "scalblnf" => c::scalblnf as *const (),
        "copysign" => c::copysign as *const (),
        "copysignf" => c::copysignf as *const (),
        "nan" => c::nan as *const (),
        "nanf" => c::nanf as *const (),
        "nextafter" => c::nextafter as *const (),
        "nextafterf" => c::nextafterf as *const (),
        "fdim" => c::fdim as *const (),
        "fdimf" => c::fdimf as *const (),
        "fmax" => c::fmax as *const (),
        "fmaxf" => c::fmaxf as *const (),
        "fmin" => c::fmin as *const (),
        "fminf" => c::fminf as *const (),
        "fma" => c::fma as *const (),
        "fmaf" => c::fmaf as *const (),
        "erf" => c::erf as *const (),
        "erff" => c::erff as *const (),
        "erfc" => c::erfc as *const (),
        "erfcf" => c::erfcf as *const (),
        "lgamma" => c::lgamma as *const (),
        "lgammaf" => c::lgammaf as *const (),
        "tgamma" => c::tgamma as *const (),
        "tgammaf" => c::tgammaf as *const (),
        "lgamma_r" => c::lgamma_r as *const (),
        "lgammaf_r" => c::lgammaf_r as *const (),
        "sincos" => c::sincos as *const (),
        "sincosf" => c::sincosf as *const (),
        "exp10" => c::exp10 as *const (),
        "exp10f" => c::exp10f as *const (),
        "__fpclassifyd" => c::__fpclassifyd as *const (),
        "__fpclassifyf" => c::__fpclassifyf as *const (),
        "__isinff" => c::__isinff as *const (),
        "__isnanf" => c::__isnanf as *const (),
        "__signbitf" => c::__signbitf as *const (),
        "__memcpy_chk" => c::memcpy as *const (),
        "__memmove_chk" => c::memmove as *const (),
        "__memset_chk" => c::memset as *const (),
        "__strcpy_chk" => c::strcpy as *const (),
        "__stpcpy_chk" => c::stpcpy as *const (),
        "__strncpy_chk" => c::strncpy as *const (),
        "__stpncpy_chk" => c::stpncpy as *const (),
        "__strcat_chk" => c::strcat as *const (),
        "__strncat_chk" => c::strncat as *const (),
        "__strlen_chk" => c::strlen as *const (),
        "__strchr_chk" => c::strchr as *const (),
        "__strrchr_chk" => c::strrchr as *const (),
        _ => return None,
    };
    Some(f as u64)
}
