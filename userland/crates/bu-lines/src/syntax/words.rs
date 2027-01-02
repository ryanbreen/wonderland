//! The words of each language, by their kinds. The names of a list that only a scanner asks for
//! are "-".
use super::{code, configured, markup, perl, scripts, shell, typed, vim, Language};

pub(super) const SH: usize = 0;
pub(super) const PYTHON: usize = 1;
pub(super) const C: usize = 2;
pub(super) const CPP: usize = 3;
pub(super) const JSON: usize = 4;
pub(super) const YAML: usize = 5;
pub(super) const JS: usize = 6;
pub(super) const TS: usize = 7;
pub(super) const TS_MEMBERS: usize = 8;
pub(super) const HTML: usize = 9;
pub(super) const HTML_ATTRIBUTES: usize = 10;
pub(super) const CSS: usize = 11;
pub(super) const CSS_VALUES: usize = 12;
pub(super) const CSS_FUNCTIONS: usize = 13;
pub(super) const CSS_TAGS: usize = 14;
pub(super) const CSS_STATES: usize = 15;
pub(super) const MAKE: usize = 17;
pub(super) const MAKE_FUNCTIONS: usize = 18;
pub(super) const RUST: usize = 19;
pub(super) const GO: usize = 20;
pub(super) const JAVA: usize = 21;
pub(super) const SQL: usize = 22;
pub(super) const TOML: usize = 27;
pub(super) const DOCKER: usize = 28;
pub(super) const VIM_FUNCTIONS: usize = 30;
pub(super) const VIM_OPTIONS: usize = 31;
pub(super) const PERL: usize = 32;
pub(super) const RUBY: usize = 33;
pub(super) const PHP: usize = 34;
pub(super) const LUA: usize = 35;
pub(super) const AWK: usize = 36;
pub(super) const NGINX: usize = 37;
pub(super) const CMAKE: usize = 38;
pub(super) const CMAKE_NAMES: usize = 39;
pub(super) const TERRAFORM: usize = 40;

pub(super) const LANGUAGES: [Language; 42] = [
    Language {
        names: "sh bash zsh ksh",
        folds: false,
        scan: shell::shell,
        start: 0,
        words: &[
            (
                // Variables of the shell, in the body of a command.
                b'P',
                "BASH BASHOPTS BASHPID BASH_ALIASES BASH_ARGC BASH_ARGV BASH_CMDS BASH_COMMAND \
                 BASH_EXECUTION_STRING BASH_LINENO BASH_SOURCE BASH_SUBSHELL BASH_VERSINFO \
                 BASH_VERSION CDPATH COLUMNS COMPREPLY COMP_CWORD COMP_LINE COMP_POINT \
                 COMP_WORDBREAKS DIRSTACK ENV EUID FCEDIT FIGNORE FUNCNEST GLOBIGNORE GROUPS \
                 HISTCMD HISTCONTROL HISTFILE HISTFILESIZE HISTIGNORE HISTSIZE HISTTIMEFORMAT \
                 HOME HOSTFILE HOSTNAME HOSTTYPE IFS IGNOREEOF INPUTRC LANG LC_ALL LC_COLLATE \
                 LC_CTYPE LC_MESSAGES LC_NUMERIC LINENO LINES MACHTYPE MAIL MAILCHECK MAILPATH \
                 OLDPWD OPTARG OPTERR OPTIND OSTYPE PATH PPID PROMPT_COMMAND PS0 PS1 PS2 PS3 \
                 PS4 PWD RANDOM READLINE_LINE REPLY SECONDS SHELL SHELLOPTS SHLVL TIMEFORMAT \
                 TMPDIR UID auto_resume",
            ),
            (
            b'T',
            "alias bg bind break builtin caller cat cd chmod clear command compgen complete \
                 compopt continue cp declare dirs disown du echo egrep enable eval exec exit \
                 export expr false fc fg fgrep find getopts grep hash head help history jobs \
                 kill less let local logout ls mapfile mkdir mv newgrp nice nohup popd printf \
                 pushd pwd read readarray readonly return rm rmdir sed set shift shopt sleep \
                 sort source strip stty suspend tail test times touch tput trap true type \
                 typeset ulimit umask unalias unset wait",
        ),
        ],
    },
    Language {
        names: "python python3",
        folds: false,
        scan: code::python,
        start: 0,
        words: &[
            (
                b'T',
                "as assert async await break class continue def del global lambda nonlocal pass \
                 return with yield",
            ),
            (
                b'U',
                "Ellipsis False None NotImplemented True __debug__ __import__ abs all any ascii \
                 bin bool breakpoint bytearray bytes callable chr classmethod compile complex \
                 copyright credits delattr dict dir divmod enumerate eval exec exit filter \
                 float format frozenset getattr globals hasattr hash help hex id input int \
                 isinstance issubclass iter len license list locals map max memoryview min next \
                 object oct open ord pow print property quit range repr reversed round set \
                 setattr slice sorted staticmethod str sum super tuple type vars zip",
            ),
            (b'c', "elif else if"),
            (b'i', "from import"),
            (b'o', "and in is not or"),
            (b'r', "for while"),
            (
                b't',
                "ArithmeticError AssertionError AttributeError BaseException BlockingIOError \
                 BrokenPipeError BufferError BytesWarning ChildProcessError \
                 ConnectionAbortedError ConnectionError ConnectionRefusedError \
                 ConnectionResetError DeprecationWarning EOFError EnvironmentError Exception \
                 FileExistsError FileNotFoundError FloatingPointError FutureWarning \
                 GeneratorExit IOError ImportError ImportWarning IndentationError IndexError \
                 InterruptedError IsADirectoryError KeyError KeyboardInterrupt LookupError \
                 MemoryError ModuleNotFoundError NameError NotADirectoryError \
                 NotImplementedError OSError OverflowError PendingDeprecationWarning \
                 PermissionError ProcessLookupError RecursionError ReferenceError \
                 ResourceWarning RuntimeError RuntimeWarning StopAsyncIteration StopIteration \
                 SyntaxError SyntaxWarning SystemError SystemExit TabError TimeoutError \
                 TypeError UnboundLocalError UnicodeDecodeError UnicodeEncodeError UnicodeError \
                 UnicodeTranslateError UnicodeWarning UserWarning ValueError Warning \
                 WindowsError ZeroDivisionError",
            ),
            (b'x', "except finally raise try"),
        ],
    },
    Language {
        names: "c objc arduino",
        folds: false,
        scan: code::c,
        start: 0,
        words: &[
            (
                b'K',
                "BUFSIZ CHAR_BIT CHAR_MAX CHAR_MIN CLOCKS_PER_SEC DBL_EPSILON DBL_MAX DBL_MIN \
                 E2BIG EACCES EADDRINUSE EAGAIN EALREADY EBADF EBUSY ECANCELED ECHILD \
                 ECONNREFUSED ECONNRESET EDOM EEXIST EFAULT EFBIG EILSEQ EINPROGRESS EINTR \
                 EINVAL EIO EISDIR ELOOP EMFILE EMLINK ENAMETOOLONG ENFILE ENODEV ENOENT \
                 ENOEXEC ENOMEM ENOSPC ENOSYS ENOTBLK ENOTCONN ENOTDIR ENOTEMPTY ENOTSUP ENOTTY \
                 ENXIO EOF EOVERFLOW EPERM EPIPE EPROTO ERANGE EROFS ESPIPE ESRCH ETIMEDOUT \
                 EWOULDBLOCK EXDEV EXIT_FAILURE EXIT_SUCCESS FILENAME_MAX FLT_EPSILON FLT_MAX \
                 FLT_MIN FLT_RADIX FOPEN_MAX HUGE_VAL INFINITY INT16_MAX INT32_MAX INT32_MIN \
                 INT64_MAX INT8_MAX INT8_MIN INTMAX_MAX INTPTR_MAX INT_MAX INT_MIN LC_ALL \
                 LC_COLLATE LC_CTYPE LC_MONETARY LC_NUMERIC LC_TIME LDBL_MAX LLONG_MAX \
                 LLONG_MIN LONG_MAX LONG_MIN L_tmpnam MB_CUR_MAX MB_LEN_MAX M_1_PI M_E M_LN2 \
                 M_LOG2E M_PI M_PI_2 M_PI_4 M_SQRT2 NAN NULL PTRDIFF_MAX RAND_MAX SCHAR_MAX \
                 SCHAR_MIN SEEK_CUR SEEK_END SEEK_SET SHRT_MAX SHRT_MIN SIGABRT SIGALRM SIGBUS \
                 SIGCHLD SIGCONT SIGFPE SIGHUP SIGILL SIGINT SIGKILL SIGPIPE SIGQUIT SIGSEGV \
                 SIGSTOP SIGTERM SIGTRAP SIGTSTP SIGTTIN SIGTTOU SIGURG SIGUSR1 SIGUSR2 \
                 SIGWINCH SIG_DFL SIG_ERR SIG_IGN SIZE_MAX STDIN_FILENO STDOUT_FILENO TMP_MAX \
                 UCHAR_MAX UINT16_MAX UINT32_MAX UINT64_MAX UINT8_MAX UINTMAX_MAX UINTPTR_MAX \
                 UINT_MAX ULLONG_MAX ULONG_MAX USHRT_MAX WCHAR_MAX WEOF _IOFBF _IOLBF _IONBF \
                 __DATE__ __FILE__ __LINE__ __STDC_HOSTED__ __STDC_NO_THREADS__ \
                 __STDC_VERSION__ __STDC__ __TIME__ __VA_ARGS__ __VA_OPT__ __func__ false \
                 nullptr stderr stdin stdout true",
            ),
            (b'T', "asm break continue goto return"),
            (
                b'Y',
                "DIR FILE _Bool _Complex _Imaginary bool char char16_t char32_t char8_t clock_t \
                 complex div_t double float fpos_t imaginary int int16_t int32_t int64_t int8_t \
                 int_fast8_t int_least16_t int_least8_t intmax_t intptr_t jmp_buf ldiv_t long \
                 max_align_t mbstate_t off_t ptrdiff_t short sig_atomic_t signed size_t ssize_t \
                 time_t uint16_t uint32_t uint64_t uint8_t uint_fast32_t uint_least8_t \
                 uintmax_t uintptr_t unsigned va_list void wchar_t wctrans_t wctype_t wint_t",
            ),
            (b'c', "else if switch"),
            (b'l', "case default"),
            (
                b'o',
                "_Alignof _Generic _Static_assert alignof sizeof static_assert typeof \
                 typeof_unqual",
            ),
            (b'r', "do for while"),
            (
                b's',
                "_Alignas _Atomic _Noreturn _Thread_local alignas auto const constexpr extern \
                 inline noreturn register restrict static thread_local volatile",
            ),
            (b't', "enum struct typedef union"),
        ],
    },
    Language {
        names: "cpp",
        folds: false,
        scan: code::cpp,
        start: 0,
        words: &[
            (b'B', "false true"),
            (
                b'K',
                "BUFSIZ CHAR_BIT CHAR_MAX CHAR_MIN CLOCKS_PER_SEC DBL_EPSILON DBL_MAX DBL_MIN \
                 E2BIG EACCES EADDRINUSE EAGAIN EALREADY EBADF EBUSY ECANCELED ECHILD \
                 ECONNREFUSED ECONNRESET EDOM EEXIST EFAULT EFBIG EILSEQ EINPROGRESS EINTR \
                 EINVAL EIO EISDIR ELOOP EMFILE EMLINK ENAMETOOLONG ENFILE ENODEV ENOENT \
                 ENOEXEC ENOMEM ENOSPC ENOSYS ENOTBLK ENOTCONN ENOTDIR ENOTEMPTY ENOTSUP ENOTTY \
                 ENXIO EOF EOVERFLOW EPERM EPIPE EPROTO ERANGE EROFS ESPIPE ESRCH ETIMEDOUT \
                 EWOULDBLOCK EXDEV EXIT_FAILURE EXIT_SUCCESS FILENAME_MAX FLT_EPSILON FLT_MAX \
                 FLT_MIN FLT_RADIX FOPEN_MAX HUGE_VAL INFINITY INT16_MAX INT32_MAX INT32_MIN \
                 INT64_MAX INT8_MAX INT8_MIN INTMAX_MAX INTPTR_MAX INT_MAX INT_MIN LC_ALL \
                 LC_COLLATE LC_CTYPE LC_MONETARY LC_NUMERIC LC_TIME LDBL_MAX LLONG_MAX \
                 LLONG_MIN LONG_MAX LONG_MIN L_tmpnam MB_CUR_MAX MB_LEN_MAX M_1_PI M_E M_LN2 \
                 M_LOG2E M_PI M_PI_2 M_PI_4 M_SQRT2 NAN NULL PTRDIFF_MAX RAND_MAX SCHAR_MAX \
                 SCHAR_MIN SEEK_CUR SEEK_END SEEK_SET SHRT_MAX SHRT_MIN SIGABRT SIGALRM SIGBUS \
                 SIGCHLD SIGCONT SIGFPE SIGHUP SIGILL SIGINT SIGKILL SIGPIPE SIGQUIT SIGSEGV \
                 SIGSTOP SIGTERM SIGTRAP SIGTSTP SIGTTIN SIGTTOU SIGURG SIGUSR1 SIGUSR2 \
                 SIGWINCH SIG_DFL SIG_ERR SIG_IGN SIZE_MAX STDIN_FILENO STDOUT_FILENO TMP_MAX \
                 UCHAR_MAX UINT16_MAX UINT32_MAX UINT64_MAX UINT8_MAX UINTMAX_MAX UINTPTR_MAX \
                 UINT_MAX ULLONG_MAX ULONG_MAX USHRT_MAX WCHAR_MAX WEOF _IOFBF _IOLBF _IONBF \
                 __DATE__ __FILE__ __LINE__ __STDC_HOSTED__ __STDC_NO_THREADS__ \
                 __STDC_VERSION__ __STDC__ __TIME__ __VA_ARGS__ __VA_OPT__ __cplusplus __func__ \
                 nullptr stderr stdin stdout",
            ),
            (
                b'T',
                "asm break co_await co_return co_yield const_cast continue delete dynamic_cast \
                 friend goto new private protected public reinterpret_cast requires return \
                 static_cast this using",
            ),
            (
                b'Y',
                "DIR FILE _Complex _Imaginary auto bool char char16_t char32_t char8_t clock_t \
                 complex div_t double explicit final float fpos_t imaginary inline int int16_t \
                 int32_t int64_t int8_t int_fast8_t int_least16_t int_least8_t intmax_t \
                 intptr_t jmp_buf ldiv_t long max_align_t mbstate_t nullptr_t off_t override \
                 ptrdiff_t short sig_atomic_t signed size_t ssize_t time_t uint16_t uint32_t \
                 uint64_t uint8_t uint_fast32_t uint_least8_t uintmax_t uintptr_t unsigned \
                 va_list virtual void wchar_t wctrans_t wctype_t wint_t",
            ),
            (b'c', "else if switch"),
            (b'i', "export import module"),
            (b'l', "case default"),
            (
                b'o',
                "alignof and and_eq bitand bitor compl not not_eq operator or or_eq sizeof \
                 static_assert typeid xor xor_eq",
            ),
            (b'r', "do for while"),
            (
                b's',
                "alignas const consteval constexpr constinit decltype extern mutable register \
                 static thread_local volatile",
            ),
            (
                b't',
                "class concept enum namespace struct template typedef typename union",
            ),
            (b'x', "catch noexcept throw try"),
        ],
    },
    Language {
        names: "json jsonc json5",
        folds: false,
        scan: markup::json,
        start: 0,
        words: &[(b'B', "false true"), (b'U', "null")],
    },
    Language {
        names: "yaml",
        folds: false,
        scan: markup::yaml,
        start: 0,
        words: &[(
            b'K',
            "FALSE False NULL Null TRUE True false null true",
        )],
    },
    Language {
        names: "javascript javascriptreact",
        folds: false,
        scan: code::javascript,
        start: 0,
        words: &[
            (b'B', "false true"),
            (b'I', "arguments this"),
            (b'T', "await return with yield"),
            (
                b'Y',
                "Array Boolean Date Function Number Object RegExp String",
            ),
            (b'c', "break continue else if switch"),
            (
                b'k',
                "abstract alert async boolean byte char class confirm const debugger document \
                 double enum event export extends final float from function goto implements \
                 import int interface let location long native null package parent private \
                 prompt protected public self short status super synchronized throws top \
                 transient undefined var volatile window",
            ),
            (b'l', "case default"),
            (b'o', "delete instanceof new typeof"),
            (b'r', "do for in of while"),
            (b's', "static"),
            (b'x', "catch escape finally throw try unescape"),
        ],
    },
    Language {
        names: "typescript typescriptreact",
        folds: false,
        scan: typed::typescript,
        start: 0,
        words: &[
            (b'B', "false null true undefined"),
            (
                b'I',
                "const delete enum in instanceof let new typeof using var void",
            ),
            (b'T', "return with yield"),
            (b'U', "constructor test"),
            (
                b'X',
                "abstract as catch declare export finally from import namespace satisfies throw \
                 try",
            ),
            (
                b'Y',
                "any bigint boolean never number object string symbol unknown",
            ),
            (b'c', "break case continue default else if switch"),
            (
                b'k',
                "async await class extends function implements interface keyof override private \
                 protected public readonly type",
            ),
            (b'r', "do for of while"),
            (b's', "static"),
            (
                b't',
                "Array ArrayBuffer Boolean Buffer DataView Date Element Error EvalError \
                 Float32Array Float64Array Function Generator HTMLElement Int8Array Intl \
                 Iterator JSON Map Math Node Number Object Promise Proxy RangeError \
                 ReferenceError Reflect RegExp Request Response Set String Symbol SyntaxError \
                 TypeError URIError URL Uint8Array Uint8ClampedArray WeakMap WeakSet alert \
                 arguments clearTimeout confirm console decodeURI decodeURIComponent document \
                 encodeURI encodeURIComponent eval exports fetch find global history isFinite \
                 isNaN length location module name navigator parent parseFloat parseInt process \
                 prompt prototype screen self setInterval setTimeout status super this top \
                 window",
            ),
        ],
    },
    Language {
        names: "-",
        folds: false,
        scan: typed::typescript,
        start: 0,
        words: &[
            (
                b'k',
                "add addEventListener append appendChild apply assign back bind body call catch \
                 charAt charCodeAt clear concat contains cookie count createElement \
                 currentTarget default defineProperty delete endsWith entries error every exec fill \
                 filter finally findIndex firstChild flat flatMap forEach forward get getDay \
                 getElementById getFullYear getHours getItem getMonth getTime has \
                 hasOwnProperty hash head headers href id includes indexOf info join keys \
                 lastChild lastIndexOf length localeCompare location log map match method name \
                 next nextSibling normalize padEnd padStart parentElement parentNode pathname \
                 pop preventDefault push put querySelector querySelectorAll reduce reload \
                 removeEventListener removeItem repeat replace replaceAll reverse search send \
                 set setItem sign size slice some sort splice split startsWith status \
                 stopPropagation submit substring target test textContent then time timeEnd \
                 title toFixed toISOString toLocaleString toLowerCase toPrecision toString \
                 toUpperCase trim trimEnd trimStart type url valueOf values warn write",
            ),
            (b't', "blur document fetch find focus isFinite isNaN parseFloat parseInt setInterval setTimeout top window"),
        ],
    },
    Language {
        names: "html xhtml xml htmldjango svg",
        folds: true,
        scan: markup::html,
        start: 0,
        words: &[(
            b'T',
            "a abbr acronym address applet area article aside audio b base basefont bdi bdo \
                 big blockquote body br button canvas caption center cite code col colgroup \
                 data datalist dd del details dfn dialog dir div dl dt embed fieldset \
                 em figcaption figure font footer form frame frameset h1 h2 h3 h4 h5 h6 i head header hr html \
                 iframe img input ins isindex kbd keygen label legend li link main map mark \
                 menu menuitem meta meter nav noframes noscript object ol optgroup option \
                 output p param picture pre progress q rp rt ruby s samp section select slot textarea \
                 small source span strike strong sub summary sup table tbody td template tfoot th \
                 thead time title tr track tt u ul var video wbr",
        )],
    },
    Language {
        names: "-",
        folds: true,
        scan: markup::html,
        start: 0,
        words: &[(
            b'Y',
            "abbr accept accept-charset accesskey action align alt aria-hidden aria-label \
                 async autocomplete autofocus autoplay bgcolor border cellpadding cellspacing \
                 charset checked cite class clear color cols colspan content contenteditable \
                 controls coords crossorigin data data-foo-bar data-x datetime default defer \
                 dir dirname disabled download draggable enctype face for form formaction \
                 formmethod formnovalidate formtarget frameborder headers height hidden high \
                 href hreflang http-equiv icon id inputmode integrity is itemprop itemscope \
                 itemtype kind label lang language list loading loop low marginheight max \
                 maxlength media method min minlength multiple muted name nonce novalidate open \
                 optimum pattern ping placeholder poster preload readonly referrerpolicy rel \
                 required reversed role rows rowspan sandbox scope scrolling selected shape \
                 size sizes slot span spellcheck src srcdoc srclang srcset start step style \
                 summary tabindex target title translate type usemap valign value width wrap",
        )],
    },
    Language {
        names: "css scss less",
        folds: true,
        scan: markup::css,
        start: 0,
        words: &[(
            b's',
            "align-content align-items align-self all animation animation-delay \
                 animation-direction animation-duration animation-fill-mode \
                 animation-iteration-count animation-name animation-play-state \
                 animation-timing-function appearance aspect-ratio backface-visibility \
                 background background-attachment background-clip background-color \
                 background-image background-origin background-position background-repeat \
                 background-size border border-block border-bottom border-bottom-color \
                 border-bottom-left-radius border-bottom-right-radius border-bottom-style \
                 border-bottom-width border-collapse border-color border-image \
                 border-image-outset border-image-repeat border-image-slice border-image-source \
                 border-image-width border-left border-left-color border-left-style \
                 border-left-width border-radius border-right border-right-color \
                 border-right-style border-right-width border-spacing border-style border-top \
                 border-top-color border-top-left-radius border-top-right-radius \
                 border-top-style border-top-width border-width bottom box-decoration-break \
                 box-shadow box-sizing break-after break-before break-inside caption-side clear \
                 clip color column-count column-fill column-gap column-rule column-rule-color \
                 column-rule-style column-rule-width column-span column-width columns content \
                 counter-increment counter-reset cursor direction display empty-cells filter \
                 flex flex-basis flex-direction flex-flow flex-grow flex-shrink flex-wrap float \
                 font font-display font-family font-feature-settings font-kerning font-size \
                 font-size-adjust font-stretch font-style font-variant font-variant-caps \
                 font-variant-numeric font-weight gap grid grid-area grid-auto-columns \
                 grid-auto-flow grid-auto-rows grid-column grid-column-end grid-column-gap \
                 grid-column-start grid-gap grid-row grid-row-end grid-row-gap grid-row-start \
                 grid-template grid-template-areas grid-template-columns grid-template-rows \
                 hanging-punctuation height hyphens image-rendering justify-content \
                 justify-items justify-self left letter-spacing line-break line-height \
                 list-style list-style-image list-style-position list-style-type margin \
                 margin-bottom margin-left margin-right margin-top max-height max-width \
                 min-height min-width object-fit object-position opacity order orphans outline \
                 outline-color outline-offset outline-style outline-width overflow \
                 overflow-wrap overflow-x overflow-y padding padding-bottom padding-left \
                 padding-right padding-top page-break-after page-break-before page-break-inside \
                 perspective perspective-origin pointer-events position quotes resize right \
                 row-gap speak src tab-size table-layout text-align text-align-last \
                 text-decoration text-indent text-justify text-overflow text-rendering \
                 text-shadow text-size-adjust text-transform top transform transform-origin \
                 transform-style transition transition-delay transition-duration \
                 transition-property transition-timing-function unicode-bidi unicode-range \
                 user-select vertical-align visibility white-space widows width word-break \
                 word-spacing word-wrap z-index zoom",
        )],
    },
    Language {
        names: "-",
        folds: true,
        scan: markup::css,
        start: 0,
        words: &[(
            b'K',
            "absolute alias aliceblue all all-scroll allow-end alternate alternate-reverse \
                 always antialiased antiquewhite aqua aquamarine auto avoid avoid-page azure \
                 balance baseline beige below bidi-override bisque black blanchedalmond blink \
                 block blue blueviolet bold bolder border-box both bottom break-all break-word \
                 brown burlywood cadetblue capitalize caption cell center chartreuse chocolate \
                 circle clip clone col-resize collapse column column-reverse contain content \
                 content-box context-menu copy coral cornflowerblue cornsilk cover crimson \
                 crosshair currentcolor currentcolor cursive cyan darkblue darkgray darkgreen \
                 darkorange darkred dashed decimal decimal-leading-zero deeppink deepskyblue \
                 default digits dimgray disc dotted double e-resize ease ease-in ease-in-out \
                 ease-out ellipsis embed end expanded extra-condensed fantasy fill firebrick \
                 fit-content fixed flex flex-end flex-start flow-root forestgreen forwards \
                 fuchsia gainsboro geometricprecision georgian gold goldenrod gray green \
                 greenyellow grey grid groove hebrew help hidden hide horizontal hotpink icon \
                 indianred indigo infinite inherit initial inline inline-block inline-flex \
                 inline-grid inline-table inset inside inter-word invert italic ivory justify \
                 khaki landscape large larger last lavender lightblue lighter lightgray \
                 lightgreen lightgrey lime limegreen line-through linear list-item local \
                 lower-alpha lower-greek lower-latin lower-roman lowercase ltr magenta maroon \
                 max-content medium menu middle midnightblue min-content monospace move \
                 n-resize navy ne-resize nesw-resize no-close-quote no-drop no-repeat none \
                 normal not-allowed nowrap nw-resize oblique off olive on open-quote \
                 optimizelegibility optimizespeed optional orange orangered orchid outset \
                 outside overline padding-box page paused pink plum pointer portrait pre \
                 pre-line pre-wrap preserve-3d progress purple rebeccapurple red repeat \
                 repeat-x repeat-y reverse revert ridge round row row-resize row-reverse \
                 royalblue rtl running s-resize salmon sans-serif scale-down scroll se-resize \
                 seagreen semi-condensed separate serif sienna silver skyblue slateblue \
                 slategray slice small small-caps smaller snow solid space space-around \
                 space-between space-evenly square start static steelblue step-end step-start \
                 sticky stretch stroke sub subpixel-antialiased super sw-resize table \
                 table-caption table-cell table-column table-row tan teal text text-bottom \
                 text-top thick thin thistle tomato top transparent turquoise ultra-condensed \
                 underline unset upper-alpha upper-latin upper-roman uppercase vertical \
                 vertical-text violet visible w-resize wait wheat white whitesmoke wrap \
                 wrap-reverse x-large x-small xx-large xx-small yellow zoom-in zoom-out",
        )],
    },
    Language {
        names: "-",
        folds: true,
        scan: markup::css,
        start: 0,
        words: &[(
            b'U',
            "attr blur brightness calc conic-gradient contrast counter cubic-bezier \
                 drop-shadow format grayscale hsl hsla hue-rotate linear-gradient matrix \
                 opacity perspective radial-gradient rect rgb rgba rotate rotatex saturate \
                 scale scale3d scalex sepia skew skewx steps translate translate3d translatex \
                 translatey url var",
        )],
    },
    Language {
        names: "-",
        folds: true,
        scan: markup::css,
        start: 0,
        words: &[(
            b'T',
            "* a abbr address area article aside audio b base bdi bdo blockquote body br \
                 button canvas caption cite code col colgroup data datalist dd del details dfn \
                 dialog div dl dt em embed fieldset figcaption figure footer form h1 h2 h3 h4 h5 h6 head hgroup \
                 header hr html i iframe img input ins kbd label legend li link main map mark \
                 menu meta meter nav noscript object ol optgroup option output p param picture \
                 pre progress q rp rt ruby s samp script section select small source span \
                 strong style sub summary sup svg table tbody td textarea tfoot th thead time \
                 title tr track u ul var video wbr",
        )],
    },
    Language {
        names: "-",
        folds: true,
        scan: markup::css,
        start: 0,
        words: &[(
            b'P',
            "active after before checked disabled empty enabled first-child first-letter \
                 first-line first-of-type focus focus-visible focus-within hover invalid \
                 last-child last-of-type link only-child placeholder root selection target \
                 visited",
        )],
    },
    Language {
        names: "markdown",
        folds: false,
        scan: markup::markdown,
        start: 0,
        words: &[],
    },
    Language {
        names: "make",
        folds: false,
        scan: shell::make,
        start: 0,
        words: &[
            (b'D', "define endef"),
            (b'T', "export override unexport vpath"),
            (b'i', "-include include sinclude"),
            (b'p', "else endif ifdef ifeq ifndef ifneq"),
        ],
    },
    Language {
        names: "-",
        folds: false,
        scan: shell::make,
        start: 0,
        words: &[(
            b'T',
            "abspath addprefix addsuffix and basename call dir error eval file filter \
                 filter-out findstring firstword flavor foreach guile if info join lastword \
                 notdir or origin patsubst realpath shell sort strip subst suffix value warning \
                 wildcard word wordlist words",
        )],
    },
    Language {
        names: "rust",
        folds: false,
        scan: code::rust,
        start: 0,
        words: &[
            (b'B', "false true"),
            (
                b'E',
                "abstract become do final override priv typeof unsized virtual",
            ),
            (b'I', "default extern super unsafe"),
            (b'K', "Err None Ok Some self"),
            (b'U', "for"),
            (
                b'Y',
                "AsMut AsRef Box Clone Copy Default DoubleEndedIterator Drop Eq \
                 ExactSizeIterator Extend Fn FnMut FnOnce From Into IntoIterator Iterator \
                 Option Ord PartialEq PartialOrd Result Self Send Sized String Sync ToOwned \
                 ToString Vec bool char f32 f64 i128 i16 i32 i64 i8 isize str u128 u16 u32 u64 \
                 u8 usize",
            ),
            (b'c', "else if in loop match while"),
            (
                b'k',
                "async await box break continue crate dyn enum fn impl let macro mod pub return \
                 struct trait try type union use where yield",
            ),
            (b'o', "as"),
            (b's', "const move mut ref static"),
        ],
    },
    Language {
        names: "go",
        folds: false,
        scan: code::go,
        start: 0,
        words: &[
            (b'B', "false true"),
            (
                b'I',
                "append cap clear close complex copy delete imag len make max min new panic \
                 print println real recover",
            ),
            (b'K', "iota nil"),
            (
                b'T',
                "break continue defer fallthrough go goto package return",
            ),
            (
                b'Y',
                "any bool byte chan comparable complex128 complex64 error float32 float64 int \
                 int16 int32 int64 int8 map rune string uint uint16 uint32 uint64 uint8 uintptr",
            ),
            (b'c', "else if select switch"),
            (b'k', "func interface struct type"),
            (b'l', "case default"),
            (b'r', "for range"),
        ],
    },
    Language {
        names: "java",
        folds: false,
        scan: code::java,
        start: 0,
        words: &[
            (b'B', "false true"),
            (b'E', "const goto"),
            (b'K', "null"),
            (b'T', "assert return"),
            (b'Y', "boolean byte char double float int long short void"),
            (b'c', "break continue else if switch"),
            (b'd', "super this"),
            (b'i', "import native package"),
            (b'l', "case default when"),
            (b'o', "instanceof new var yield"),
            (b'r', "do for while"),
            (
                b's',
                "abstract class enum extends final implements interface non-sealed permits \
                 private protected public record sealed static strictfp synchronized throws \
                 transient volatile",
            ),
            (b'x', "catch finally throw try"),
        ],
    },
    Language {
        names: "sql mysql plsql",
        folds: true,
        scan: code::sql,
        start: 0,
        words: &[
            (
                b'T',
                "all alter analyze and any audit between comment commit create delete distinct \
                 drop escape execute exists explain grant in insert intersect like lock minus \
                 noaudit not or out prior rename revoke rollback savepoint select set some \
                 truncate union update",
            ),
            (
                b'U',
                "abs acos avg cast ceil coalesce concat convert count current_date \
                 current_timestamp decode dense_rank extract first floor greatest least length \
                 lower lpad ltrim max min mod nullif nvl power rank replace round rpad rtrim \
                 sqrt substr sum sysdate to_char to_date trim uid upper user",
            ),
            (
                b'X',
                "access add as asc begin by case check cluster column compress connect cross \
                 current cursor default desc else elsif end exception exclusive false file for \
                 from function group having identified if immediate increment index initial \
                 initrans inner into is join left level loop maxextents mode modify nocompress \
                 nowait null of offline on online option order outer pctfree privileges \
                 procedure public resource return right row rowlabel rownum rows session share \
                 size start successful synonym table then to trigger true type unique using \
                 validate values view when whenever where with",
            ),
            (
                b'Y',
                "blob boolean char character clob date datetime decimal float int integer long \
                 mlslabel number numeric raw real rowid smallint timestamp varchar varchar2 \
                 varray",
            ),
        ],
    },
    Language {
        names: "diff patch",
        folds: false,
        scan: markup::diff,
        start: 0,
        words: &[],
    },
    Language {
        names: "gitcommit",
        folds: false,
        scan: markup::commit,
        start: 0,
        words: &[],
    },
    Language {
        names: "dosini ini gitconfig editorconfig systemd",
        folds: false,
        scan: markup::ini,
        start: 0,
        words: &[],
    },
    Language {
        names: "conf config sshconfig sshdconfig fstab crontab",
        folds: false,
        scan: markup::conf,
        start: 0,
        words: &[],
    },
    Language {
        names: "toml",
        folds: false,
        scan: markup::toml,
        start: 0,
        words: &[(b'B', "false true")],
    },
    Language {
        names: "dockerfile",
        folds: true,
        scan: shell::docker,
        start: 0,
        words: &[(
            b'k',
            "add arg cmd copy entrypoint env expose from healthcheck label maintainer \
                 onbuild run shell stopsignal user volume workdir",
        )],
    },
    Language {
        names: "vim",
        folds: false,
        scan: vim::vim,
        start: 0,
        words: &[],
    },
    Language {
        names: "-",
        folds: false,
        scan: vim::vim,
        start: 0,
        words: &[(
            b'U',
            "abs append argc argv bufadd bufexists bufload bufname bufnr bufwinnr byteidx \
                 call ceil changenr char2nr col copy count cursor cursorcharpos deepcopy \
                 delete diff_filler empty escape eval executable exepath exists expand extend \
                 feedkeys filereadable filter floor fnamemodify foldclosed foldclosedend \
                 foldlevel foldtext function get getbufline getbufvar getchar getcmdline \
                 getcmdpos getcurpos getcwd getftime getline getloclist getpos getqflist \
                 getreg getregtype getwinvar glob globpath has has_key histadd histget hlID \
                 hlexists iconv indent index input inputsecret insert isdirectory islocked \
                 items job_start join json_decode json_encode keys len line line2byte \
                 localtime map maparg mapcheck match matchadd matcharg matchend matchlist \
                 matchstr max min mkdir mode nextnonblank nr2char pathshorten popup_create \
                 pow prevnonblank printf pumvisible range readfile reltime reltimestr remove \
                 repeat resolve reverse round screencol search searchpair searchpairpos \
                 searchpos setbufvar setcmdpos setline setloclist setpos setqflist setreg \
                 settabvar setwinvar shellescape simplify sinh sort soundfold spellbadword \
                 split sqrt str2float str2nr strcharpart strchars strdisplaywidth strftime \
                 strgetchar stridx string strlen strpart strridx strtrans strwidth submatch \
                 substitute swapname synID synIDattr synstack system systemlist \
                 tabpagebuflist tabpagenr tempname term_start timer_start timer_stop tolower \
                 toupper trim trunc type undofile uniq values virtcol visualmode win_getid \
                 win_gotoid winbufnr wincol winheight winline winnr winrestcmd winrestview \
                 winsaveview wordcount writefile",
        )],
    },
    Language {
        names: "-",
        folds: false,
        scan: vim::vim,
        start: 0,
        words: &[(
            b'P',
            "acd ai allowblank ambiwidth ar autochdir autoindent autoread autowrite aw \
                 background backspace backup backupdir bdir belloff bg bh bin binary bk bo \
                 breakindent bri bs bt bufhidden buftype cb cc cf ch cin cindent cino \
                 cinoptions clipboard cmdheight cms co cole colorcolumn columns com comments \
                 commentstring compatible complete completeopt conceallevel confirm \
                 copyindent cot cp cpo cpoptions cpt cscopetag cuc cul cursorcolumn \
                 cursorline cursorlineopt define dictionary diff diffopt digraph dip dir \
                 directory display dy efm enc encoding endofline eol equalalways errorbells \
                 errorformat et expandtab exrc fcl fcs fdc fde fdl fdls fdm fdn fdo fdt fen \
                 fenc fencs ff ffs fileencoding fileencodings fileformat fileformats filetype \
                 fillchars fixendofline fmr fo foldclose foldcolumn foldenable foldexpr \
                 foldlevel foldlevelstart foldmarker foldmethod foldminlines foldnestmax \
                 foldopen foldtext formatexpr formatoptions formatprg ft gdefault gfn go gp \
                 grepformat grepprg guicursor guifont guioptions helpheight hi hid hidden \
                 history hls hlsearch ic ignorecase inccommand include includeexpr incsearch \
                 indentexpr infercase is isk iskeyword joinspaces keywordprg laststatus \
                 lazyredraw lbr lcs linebreak lines linespace list listchars ls lz ma magic \
                 makeprg mat matchpairs matchtime maxmempattern ml mls modeline modelines \
                 modifiable mouse mousemodel mp mps nf nobackup nocompatible nocp \
                 noerrorbells noexpandtab nonumber noswapfile novisualbell nowrap nrformats \
                 nu number numberwidth nuw ofu omnifunc pa paste path ph preserveindent \
                 previewheight pumheight re readonly regexpengine relativenumber report rnu \
                 rtp ru ruler rulerformat runtimepath sb sbr sc scl scroll scrolloff scs \
                 secure sel selection selectmode sessionoptions sh shell shellslash \
                 shiftround shiftwidth shm shortmess showbreak showcmd showmatch showmode \
                 showtabline si sidescroll sidescrolloff signcolumn siso sm smartcase \
                 smartindent smarttab smd so softtabstop sol spell spellfile spelllang spl \
                 splitbelow splitright spr sr ss ssop sta stal startofline statusline stl sts \
                 suffixes sw swapfile swb swf switchbuf syn synmaxcol syntax t_8b t_8f t_Co \
                 t_EI t_SI t_SR t_ut t_vb tabline tabpagemax tabstop tag tags termguicolors \
                 textwidth tf tgc thesaurus tildeop timeout timeoutlen title titlestring tm \
                 to ts ttimeout ttimeoutlen ttm ttyfast ttymouse tw udf udir ul undodir \
                 undofile undolevels undoreload updatetime ut vb ve verbose vi viewoptions \
                 viminfo virtualedit visualbell wb wh whichwrap wig wildchar wildignore \
                 wildignorecase wildmenu wildmode wildoptions wim winheight winminheight \
                 winwidth wiw wm wmh wmnu wrap wrapmargin wrapscan writebackup ws ww",
        )],
    },
    Language {
        names: "perl",
        folds: false,
        scan: perl::perl,
        start: 0,
        words: &[
            (b'I', "STDERR STDIN STDOUT"),
            (b'P', "BEGIN END INIT"),
            (
                b'T',
                "abs accept alarm atan2 bind binmode break caller chdir chmod chomp chop chown \
                 chr chroot close closedir connect cos crypt dbmclose dbmopen delete die dump \
                 each eof eval exec exists exit exp fcntl fileno flock fork format formline \
                 getc getppid getpwnam glob gmtime goto grep hex import index int ioctl join \
                 keys kill last lc lcfirst length link listen local localtime lock log lstat \
                 map mkdir my next no oct open opendir ord our pack pipe pop pos print printf \
                 prototype push quotemeta rand read readdir readline readlink redo rename \
                 require reset return reverse rewinddir rindex rmdir say scalar seek select \
                 shift sin sleep socket sort splice split sprintf sqrt srand stat state study \
                 substr symlink syscall sysopen sysread system syswrite tell tie time times \
                 truncate uc ucfirst umask unlink unpack unshift untie use utime values vec \
                 wait waitpid wantarray warn write",
            ),
            (b'c', "default else elsif given if unless when"),
            (b'k', "sub"),
            (
                b'o',
                "and bless cmp defined do eq ge gt le lt ne not or ref undef xor",
            ),
            (b'r', "for foreach until while"),
        ],
    },
    Language {
        names: "ruby",
        folds: false,
        scan: perl::ruby,
        start: 0,
        words: &[
            (b'B', "false true"),
            (b'D', "alias class def ensure module undef"),
            (
                b'I',
                "ARGF ARGV DATA ENV RUBY_PLATFORM RUBY_VERSION STDERR STDIN STDOUT \
                 TOPLEVEL_BINDING",
            ),
            (
                b'K',
                "__ENCODING__ __FILE__ __LINE__ __callee__ __dir__ __method__ nil self",
            ),
            (
                b'M',
                "alias_method attr attr_accessor attr_reader attr_writer define_method extend \
                 include module_function prepend private private_class_method private_constant \
                 protected public public_class_method refine using",
            ),
            (
                b'T',
                "BEGIN END abort at_exit begin break do end eval exit exit! fork in loop next \
                 redo retry return trap",
            ),
            (b'c', "case else elsif if rescue then unless when"),
            (b'i', "autoload load require require_relative"),
            (b'k', "callcc caller lambda proc super yield"),
            (b'o', "and defined? not or"),
            (b'r', "for until while"),
            (b'x', "catch fail raise throw"),
        ],
    },
    Language {
        names: "php",
        folds: true,
        scan: code::php,
        start: 0,
        words: &[
            (
                b'K',
                "arrayaccess countable iterator iteratoraggregate jsonserializable serializable \
                 traversable",
            ),
            (
                b'U',
                "arrayiterator arrayobject badfunctioncallexception badmethodcallexception \
                 closure dateinterval datetime datetimezone directoryiterator domainexception \
                 errorexception exception generator datetimeimmutable pdoexception invalidargumentexception lengthexception \
                 logicexception outofboundsexception outofrangeexception overflowexception pdo \
                 rangeexception reflectionclass runtimeexception splfileobject typeerror \
                 underflowexception unexpectedvalueexception stdclass",
            ),
            (
                b'o',
                "__call __callstatic compact extract __clone __construct __debuginfo __destruct __get __invoke \
                 __isset __set __set_state __sleep __tostring __unset __wakeup",
            ),
            (b'B', "false true false true"),
            (b'D', "clone echo fn function new print"),
            (
                b'K',
                "arrayaccess countable e_all e_error iterator jsonserializable php_os \
                 php_version throwable traversable __class__ __dir__ __file__ __function__ \
                 __line__ __method__ __namespace__ __trait__",
            ),
            (
                b'T',
                "break const continue die exit goto instanceof return var yield",
            ),
            (
                b'U',
                "closure datetime errorexception exception invalidargumentexception pdo \
                 runtimeexception array_change_key_case array_chunk array_column array_combine \
                 array_count_values array_diff array_diff_key array_fill array_fill_keys \
                 array_filter array_flip array_intersect array_intersect_key array_key_exists \
                 array_key_first array_key_last array_keys array_map array_merge \
                 array_merge_recursive array_pad array_pop array_product array_push array_rand \
                 array_reduce array_replace array_reverse array_search array_shift array_slice \
                 array_splice array_sum array_unique array_unshift array_values array_walk \
                 arsort asort assert base64_decode base64_encode basename bin2hex \
                 call_user_func call_user_func_array ceil chdir checkdate chmod chr \
                 class_exists clearstatcache closedir constant copy count crc32 ctype_alpha \
                 ctype_digit curl_close curl_exec curl_init curl_setopt current date \
                 date_default_timezone_set define defined dirname each end error_get_last \
                 error_log error_reporting escapeshellarg exec explode extension_loaded fclose \
                 feof fflush fgetcsv fgets file file_exists file_get_contents file_put_contents \
                 filemtime filesize filter_input filter_var floatval flock floor flush fopen \
                 fprintf fputcsv fputs fread fscanf fseek func_get_args func_num_args \
                 function_exists fwrite get_class get_object_vars getdate getenv gettype glob \
                 gmdate hash hash_equals header headers_sent hex2bin htmlentities \
                 htmlspecialchars http_build_query http_response_code implode in_array ini_get \
                 ini_set intdiv intval is_a is_array is_bool is_callable is_dir is_file \
                 is_float is_int is_null is_numeric is_object is_readable is_string \
                 is_subclass_of is_writable iterator_to_array join json_decode json_encode key \
                 krsort ksort lcfirst log ltrim mail max mb_strlen mb_strtolower mb_strtoupper \
                 mb_substr md5 method_exists microtime min mkdir mktime move_uploaded_file \
                 mt_rand mysql_query mysqli_connect mysqli_query next nl2br number_format \
                 ob_end_clean ob_get_clean ob_start opendir parse_str parse_url password_hash \
                 password_verify pathinfo phpinfo phpversion pow preg_match preg_match_all \
                 preg_quote preg_replace preg_replace_callback preg_split print_r printf \
                 property_exists rand random_bytes random_int range rawurlencode readdir \
                 readfile realpath register_shutdown_function rename reset rmdir round rsort \
                 rtrim scandir serialize session_destroy session_id session_start \
                 set_error_handler set_exception_handler setcookie sha1 shell_exec shuffle \
                 sleep sort spl_autoload_register sprintf sqrt sscanf stat stdclass \
                 str_contains str_ends_with str_ireplace str_pad str_repeat str_replace \
                 str_split str_starts_with strcasecmp strcmp strftime strip_tags stripos strlen \
                 strncmp strpos strrchr strrev strrpos strstr strtok strtolower strtotime \
                 strtoupper strtr strval substr substr_count sys_get_temp_dir system tempnam \
                 time touch trim uasort ucfirst ucwords uksort uniqid unlink unserialize \
                 urldecode urlencode usleep usort utf8_decode utf8_encode var_dump var_export \
                 version_compare vsprintf wordwrap",
            ),
            (
                b'Y',
                "null array bool boolean callable double float int integer iterable mixed never \
                 null object real string void",
            ),
            (
                b'c',
                "declare else elseif enddeclare endif endswitch if match switch",
            ),
            (b'i', "include include_once require require_once use"),
            (b'l', "case default"),
            (b'o', "and empty eval isset or unset xor"),
            (b'r', "as do endfor endforeach endwhile for foreach while"),
            (
                b's',
                "final global private protected public readonly static",
            ),
            (
                b't',
                "abstract class enum extends implements interface list namespace parent self \
                 trait",
            ),
            (b'x', "catch finally throw try"),
        ],
    },
    Language {
        names: "lua",
        folds: false,
        scan: scripts::lua,
        start: 0,
        words: &[
            (
                b'I',
                "_ENV _G _VERSION assert collectgarbage coroutine.close coroutine.create \
                 coroutine.isyieldable coroutine.resume coroutine.running coroutine.status \
                 coroutine.wrap coroutine.yield debug.debug debug.gethook debug.getinfo \
                 debug.getlocal debug.getmetatable debug.getregistry debug.getupvalue \
                 debug.getuservalue debug.sethook debug.setlocal debug.setmetatable \
                 debug.setupvalue debug.setuservalue debug.traceback debug.upvalueid \
                 debug.upvaluejoin dofile error getmetatable io.close io.flush io.input io.lines \
                 io.open io.output io.popen io.read io.stderr io.stdin io.stdout io.tmpfile \
                 io.type io.write ipairs load loadfile math.abs math.acos math.asin math.atan \
                 math.ceil math.cos math.deg math.exp math.floor math.fmod math.huge math.log \
                 math.max math.maxinteger math.min math.mininteger math.modf math.pi math.rad \
                 math.random math.randomseed math.sin math.sqrt math.tan math.tointeger math.type \
                 math.ult next os.clock os.date os.difftime os.execute os.exit os.getenv os.remove \
                 os.rename os.setlocale os.time os.tmpname package.config package.cpath \
                 package.loaded package.loadlib package.path package.preload package.searchers \
                 package.searchpath pairs pcall print rawequal rawget rawlen rawset require select \
                 self setmetatable string.byte string.char string.dump string.find string.format \
                 string.gmatch string.gsub string.len string.lower string.match string.pack \
                 string.packsize string.rep string.reverse string.sub string.unpack string.upper \
                 table.concat table.insert table.move table.pack table.remove table.sort \
                 table.unpack tonumber tostring type utf8.char utf8.charpattern utf8.codepoint \
                 utf8.codes utf8.len utf8.offset warn xpcall",
            ),
            (
                b'K',
                "false nil true",
            ),
            (
                b'T',
                "break do goto local return",
            ),
            (
                b'r',
                "for in repeat until while",
            ),
            (
                b'c',
                "else elseif if then",
            ),
            (
                b'o',
                "and not or",
            ),
            (
                b'U',
                "end function",
            ),
        ],
    },
    Language {
        names: "awk",
        folds: false,
        scan: scripts::awk,
        start: 0,
        words: &[
            (
                b'U',
                "and asort asorti atan2 bindtextdomain close compl cos dcgettext dcngettext exp \
                 fflush gensub gsub index int isarray length log lshift match mkbool mktime or \
                 patsplit rand rshift sin split sprintf sqrt srand strftime strtonum sub substr \
                 system systime tolower toupper typeof xor",
            ),
            (
                b'X',
                "ARGC ARGIND ARGV BEGIN BEGINFILE BINMODE CONVFMT END ENDFILE ENVIRON ERRNO \
                 FIELDWIDTHS FILENAME FNR FPAT FS FUNCTAB IGNORECASE LINT NF NR OFMT OFS ORS PREC \
                 PROCINFO RLENGTH ROUNDMODE RS RSTART RT SUBSEP SYMTAB TEXTDOMAIN in",
            ),
            (
                b'T',
                "break case continue default delete exit func function getline next nextfile print \
                 printf return switch",
            ),
            (
                b'c',
                "else if",
            ),
            (
                b'r',
                "do for while",
            ),
        ],
    },
    Language {
        names: "nginx",
        folds: false,
        scan: configured::nginx,
        start: 0,
        words: &[
            (
                b'Y',
                "error_page fastcgi_pass grpc_pass include internal listen memcached_pass \
                 proxy_pass root scgi_pass server server_name try_files uwsgi_pass",
            ),
            (
                b'k',
                "break if return rewrite set",
            ),
            (
                b'U',
                "absolute_redirect accept_mutex accept_mutex_delay accept_terms_of_service \
                 access_log account_key acme_certificate acme_issuer acme_shared_zone \
                 add_after_body add_before_body add_header add_header_inherit add_trailer \
                 add_trailer_inherit addition_types aio aio_write alias allow ancient_browser \
                 ancient_browser_value api auth_basic auth_basic_user_file auth_delay auth_http \
                 auth_http_header auth_http_pass_client_cert auth_http_timeout auth_jwt \
                 auth_jwt_claim_set auth_jwt_header_set auth_jwt_key_cache auth_jwt_key_file \
                 auth_jwt_key_request auth_jwt_leeway auth_jwt_require auth_jwt_type auth_oidc \
                 auth_request auth_request_set auth_require autoindex autoindex_exact_size \
                 autoindex_format autoindex_localtime challenge charset charset_map charset_types \
                 chunked_transfer_encoding client_body_buffer_size client_body_early_read \
                 client_body_in_file_only client_body_in_single_buffer client_body_temp_path \
                 client_body_timeout client_header_buffer_size client_header_timeout client_id \
                 client_max_body_size client_secret common_name_in_csr config_url \
                 connection_pool_size contact cookie_name create_full_put_path daemon dav_access \
                 dav_methods db_auth db_bind db_buffer_size db_cache db_connect_timeout db_get \
                 db_name db_next_upstream db_next_upstream_timeout db_next_upstream_tries db_pass \
                 db_read_timeout db_send_timeout db_socket_keepalive db_ssl db_ssl_certificate \
                 db_ssl_certificate_cache db_ssl_certificate_key db_ssl_ciphers \
                 db_ssl_conf_command db_ssl_crl db_ssl_key_log db_ssl_name db_ssl_password_file \
                 db_ssl_protocols db_ssl_server_name db_ssl_session_reuse \
                 db_ssl_trusted_certificate db_ssl_verify db_ssl_verify_depth db_type db_var \
                 debug_connection debug_points default_type deny directio directio_alignment \
                 disable_symlinks early_hints empty_gif enforce_initial_report env error_log \
                 error_log_tag etag events expires external_account_key extra_auth_args f4f \
                 f4f_buffer_size fastcgi_allow_upstream fastcgi_bind fastcgi_bind_dynamic \
                 fastcgi_buffer_size fastcgi_buffering fastcgi_buffers fastcgi_busy_buffers_size \
                 fastcgi_cache fastcgi_cache_background_update fastcgi_cache_bypass \
                 fastcgi_cache_key fastcgi_cache_lock fastcgi_cache_lock_age \
                 fastcgi_cache_lock_timeout fastcgi_cache_max_range_offset fastcgi_cache_methods \
                 fastcgi_cache_min_uses fastcgi_cache_path fastcgi_cache_purge \
                 fastcgi_cache_revalidate fastcgi_cache_use_stale fastcgi_cache_valid \
                 fastcgi_catch_stderr fastcgi_connect_timeout fastcgi_force_ranges \
                 fastcgi_hide_header fastcgi_ignore_client_abort fastcgi_ignore_headers \
                 fastcgi_index fastcgi_intercept_errors fastcgi_keep_conn fastcgi_limit_rate \
                 fastcgi_max_temp_file_size fastcgi_next_upstream fastcgi_next_upstream_timeout \
                 fastcgi_next_upstream_tries fastcgi_no_cache fastcgi_param fastcgi_pass_header \
                 fastcgi_pass_request_body fastcgi_pass_request_headers fastcgi_read_timeout \
                 fastcgi_request_buffering fastcgi_request_dynamic fastcgi_send_lowat \
                 fastcgi_send_timeout fastcgi_socket_keepalive fastcgi_socket_rcvbuf \
                 fastcgi_socket_sndbuf fastcgi_split_path_info fastcgi_store fastcgi_store_access \
                 fastcgi_temp_file_write_size fastcgi_temp_path flv frontchannel_logout_uri geo \
                 geoip_city geoip_country geoip_org geoip_proxy geoip_proxy_recursive \
                 google_perftools_profiles grpc_allow_upstream grpc_bind grpc_bind_dynamic \
                 grpc_buffer_size grpc_connect_timeout grpc_hide_header grpc_ignore_headers \
                 grpc_intercept_errors grpc_next_upstream grpc_next_upstream_timeout \
                 grpc_next_upstream_tries grpc_pass_header grpc_read_timeout grpc_request_dynamic \
                 grpc_send_timeout grpc_set_header grpc_socket_keepalive grpc_socket_rcvbuf \
                 grpc_socket_sndbuf grpc_ssl_certificate grpc_ssl_certificate_cache \
                 grpc_ssl_certificate_key grpc_ssl_ciphers grpc_ssl_conf_command grpc_ssl_crl \
                 grpc_ssl_key_log grpc_ssl_name grpc_ssl_password_file grpc_ssl_protocols \
                 grpc_ssl_server_name grpc_ssl_session_reuse grpc_ssl_trusted_certificate \
                 grpc_ssl_verify grpc_ssl_verify_depth gunzip gunzip_buffers gzip gzip_buffers \
                 gzip_comp_level gzip_disable gzip_http_version gzip_min_length gzip_proxied \
                 gzip_static gzip_types gzip_vary hash health_check health_check_timeout hls \
                 hls_buffers hls_forward_args hls_fragment hls_mp4_buffer_size \
                 hls_mp4_max_buffer_size http http2 http2_body_preread_size http2_chunk_size \
                 http2_idle_timeout http2_max_concurrent_pushes http2_max_concurrent_streams \
                 http2_max_field_size http2_max_header_size http2_max_requests http2_push \
                 http2_push_preload http2_recv_buffer_size http2_recv_timeout http3 http3_hq \
                 http3_max_concurrent_streams http3_stream_buffer_size if_modified_since \
                 ignore_invalid_headers image_filter image_filter_buffer image_filter_interlace \
                 image_filter_jpeg_quality image_filter_max_pixels image_filter_sharpen \
                 image_filter_transparency image_filter_webp_quality imap_auth imap_capabilities \
                 imap_client_buffer index internal_redirect ip_hash issuer js_access \
                 js_body_filter js_content js_context_reuse js_engine js_fetch_buffer_size \
                 js_fetch_ciphers js_fetch_conf_command js_fetch_keepalive \
                 js_fetch_keepalive_requests js_fetch_keepalive_time js_fetch_keepalive_timeout \
                 js_fetch_max_response_buffer_size js_fetch_protocols js_fetch_proxy \
                 js_fetch_timeout js_fetch_trusted_certificate js_fetch_verify \
                 js_fetch_verify_depth js_filter js_header_filter js_import js_include \
                 js_load_http_native_module js_load_stream_native_module js_path js_periodic \
                 js_preload_object js_preread js_set js_shared_dict_zone js_var json_max_depth \
                 json_set keepalive keepalive_disable keepalive_min_timeout keepalive_requests \
                 keepalive_time keepalive_timeout keyval keyval_zone large_client_header_buffers \
                 least_conn least_time license_pending_token license_token limit_conn \
                 limit_conn_dry_run limit_conn_log_level limit_conn_status limit_conn_zone \
                 limit_except limit_rate limit_rate_after limit_req limit_req_dry_run \
                 limit_req_log_level limit_req_status limit_req_zone limit_zone lingering_close \
                 lingering_time lingering_timeout load_module location lock_file log_format \
                 log_not_found log_subrequest logout_token_hint logout_uri mail map \
                 map_hash_bucket_size map_hash_max_size master_process match max_errors \
                 max_headers max_ranges memcached_allow_upstream memcached_bind \
                 memcached_bind_dynamic memcached_buffer_size memcached_connect_timeout \
                 memcached_gzip_flag memcached_next_upstream memcached_next_upstream_timeout \
                 memcached_next_upstream_tries memcached_read_timeout memcached_send_timeout \
                 memcached_socket_keepalive merge_slashes mgmt min_delete_depth mirror \
                 mirror_request_body modern_browser modern_browser_value mp4 mp4_buffer_size \
                 mp4_limit_rate mp4_limit_rate_after mp4_max_buffer_size mp4_start_key_frame mqtt \
                 mqtt_buffers mqtt_preread mqtt_rewrite_buffer_size mqtt_set_connect msie_padding \
                 msie_refresh multi_accept njs ntlm num_map oidc_provider open_file_cache \
                 open_file_cache_errors open_file_cache_min_uses open_file_cache_valid \
                 open_log_file_cache otel_exporter otel_resource_attr otel_service_name \
                 otel_span_attr otel_span_name otel_trace otel_trace_context output_buffers \
                 override_charset pass pcre_jit perl perl_modules perl_require perl_set pid pkce \
                 pop3_auth pop3_capabilities port_in_redirect post_logout_uri postpone_output \
                 preferred_chain preread_buffer_size preread_timeout profile protocol proxy \
                 proxy_allow_upstream proxy_bind proxy_bind_dynamic proxy_buffer proxy_buffer_size \
                 proxy_buffering proxy_buffers proxy_busy_buffers_size proxy_cache \
                 proxy_cache_background_update proxy_cache_bypass proxy_cache_convert_head \
                 proxy_cache_key proxy_cache_lock proxy_cache_lock_age proxy_cache_lock_timeout \
                 proxy_cache_max_range_offset proxy_cache_methods proxy_cache_min_uses \
                 proxy_cache_path proxy_cache_purge proxy_cache_revalidate proxy_cache_use_stale \
                 proxy_cache_valid proxy_connect_timeout proxy_cookie_domain proxy_cookie_flags \
                 proxy_cookie_path proxy_download_rate proxy_force_ranges proxy_half_close \
                 proxy_headers_hash_bucket_size proxy_headers_hash_max_size proxy_hide_header \
                 proxy_http_version proxy_ignore_client_abort proxy_ignore_headers \
                 proxy_intercept_errors proxy_limit_rate proxy_max_temp_file_size proxy_method \
                 proxy_next_upstream proxy_next_upstream_timeout proxy_next_upstream_tries \
                 proxy_no_cache proxy_pass_error_message proxy_pass_header proxy_pass_request_body \
                 proxy_pass_request_headers proxy_pass_trailers proxy_password proxy_protocol \
                 proxy_protocol_timeout proxy_read_timeout proxy_redirect proxy_request_buffering \
                 proxy_request_dynamic proxy_requests proxy_responses proxy_send_lowat \
                 proxy_send_timeout proxy_session_drop proxy_set_body proxy_set_header \
                 proxy_smtp_auth proxy_socket_keepalive proxy_socket_rcvbuf proxy_socket_sndbuf \
                 proxy_ssl proxy_ssl_alpn proxy_ssl_certificate proxy_ssl_certificate_cache \
                 proxy_ssl_certificate_key proxy_ssl_ciphers proxy_ssl_conf_command proxy_ssl_crl \
                 proxy_ssl_key_log proxy_ssl_name proxy_ssl_password_file proxy_ssl_protocols \
                 proxy_ssl_server_name proxy_ssl_session_reuse proxy_ssl_trusted_certificate \
                 proxy_ssl_verify proxy_ssl_verify_depth proxy_store proxy_store_access \
                 proxy_temp_file_write_size proxy_temp_path proxy_timeout proxy_upload_rate \
                 proxy_username queue quic_active_connection_id_limit quic_bpf quic_gso \
                 quic_host_key quic_retry random random_index read_ahead real_ip_header \
                 real_ip_recursive recursive_error_pages redirect_uri referer_hash_bucket_size \
                 referer_hash_max_size request_pool_size reset_timedout_connection resolver \
                 resolver_timeout rewrite_log satisfy scgi_allow_upstream scgi_bind \
                 scgi_bind_dynamic scgi_buffer_size scgi_buffering scgi_buffers \
                 scgi_busy_buffers_size scgi_cache scgi_cache_background_update scgi_cache_bypass \
                 scgi_cache_key scgi_cache_lock scgi_cache_lock_age scgi_cache_lock_timeout \
                 scgi_cache_max_range_offset scgi_cache_methods scgi_cache_min_uses \
                 scgi_cache_path scgi_cache_purge scgi_cache_revalidate scgi_cache_use_stale \
                 scgi_cache_valid scgi_connect_timeout scgi_force_ranges scgi_hide_header \
                 scgi_ignore_client_abort scgi_ignore_headers scgi_intercept_errors \
                 scgi_limit_rate scgi_max_temp_file_size scgi_next_upstream \
                 scgi_next_upstream_timeout scgi_next_upstream_tries scgi_no_cache scgi_param \
                 scgi_pass_header scgi_pass_request_body scgi_pass_request_headers \
                 scgi_read_timeout scgi_request_buffering scgi_request_dynamic scgi_send_timeout \
                 scgi_socket_keepalive scgi_socket_rcvbuf scgi_socket_sndbuf scgi_store \
                 scgi_store_access scgi_temp_file_write_size scgi_temp_path scope secure_link \
                 secure_link_md5 secure_link_secret send_lowat send_timeout sendfile \
                 sendfile_max_chunk server_name_in_redirect server_names_hash_bucket_size \
                 server_names_hash_max_size server_tokens session_log session_log_format \
                 session_log_zone session_store session_sync_leeway session_timeout \
                 set_real_ip_from slice smtp_auth smtp_capabilities smtp_client_buffer \
                 smtp_greeting_delay source_charset split_clients ssi ssi_last_modified \
                 ssi_min_file_chunk ssi_silent_errors ssi_types ssi_value_length ssl ssl_alpn \
                 ssl_buffer_size ssl_certificate ssl_certificate_cache ssl_certificate_compression \
                 ssl_certificate_key ssl_ciphers ssl_client_certificate ssl_conf_command ssl_crl \
                 ssl_dhparam ssl_early_data ssl_ecdh_curve ssl_ech_file ssl_engine \
                 ssl_handshake_timeout ssl_key_log ssl_object_cache_inheritable ssl_ocsp \
                 ssl_ocsp_cache ssl_ocsp_responder ssl_password_file ssl_prefer_server_ciphers \
                 ssl_preread ssl_protocols ssl_reject_handshake ssl_session_cache \
                 ssl_session_ticket_key ssl_session_tickets ssl_session_timeout ssl_stapling \
                 ssl_stapling_file ssl_stapling_responder ssl_stapling_verify \
                 ssl_trusted_certificate ssl_verify ssl_verify_client ssl_verify_depth \
                 stall_threshold starttls state state_path status status_format status_zone sticky \
                 stream stub_status sub_filter sub_filter_last_modified sub_filter_once \
                 sub_filter_types subrequest_output_buffer_size tcp_nodelay tcp_nopush thread_pool \
                 timeout timer_resolution tunnel_allow_upstream tunnel_bind tunnel_bind_dynamic \
                 tunnel_buffer_size tunnel_connect_timeout tunnel_next_upstream \
                 tunnel_next_upstream_timeout tunnel_next_upstream_tries tunnel_pass \
                 tunnel_read_timeout tunnel_send_lowat tunnel_send_timeout tunnel_socket_keepalive \
                 tunnel_socket_rcvbuf tunnel_socket_sndbuf types types_hash_bucket_size \
                 types_hash_max_size underscores_in_headers uninitialized_variable_warn upstream \
                 upstream_conf uri usage_report use user userid userid_domain userid_expires \
                 userid_flags userid_mark userid_name userid_p3p userid_path userid_service \
                 userinfo uwsgi_allow_upstream uwsgi_bind uwsgi_bind_dynamic uwsgi_buffer_size \
                 uwsgi_buffering uwsgi_buffers uwsgi_busy_buffers_size uwsgi_cache \
                 uwsgi_cache_background_update uwsgi_cache_bypass uwsgi_cache_key uwsgi_cache_lock \
                 uwsgi_cache_lock_age uwsgi_cache_lock_timeout uwsgi_cache_max_range_offset \
                 uwsgi_cache_methods uwsgi_cache_min_uses uwsgi_cache_path uwsgi_cache_purge \
                 uwsgi_cache_revalidate uwsgi_cache_use_stale uwsgi_cache_valid \
                 uwsgi_connect_timeout uwsgi_force_ranges uwsgi_hide_header \
                 uwsgi_ignore_client_abort uwsgi_ignore_headers uwsgi_intercept_errors \
                 uwsgi_limit_rate uwsgi_max_temp_file_size uwsgi_modifier1 uwsgi_modifier2 \
                 uwsgi_next_upstream uwsgi_next_upstream_timeout uwsgi_next_upstream_tries \
                 uwsgi_no_cache uwsgi_param uwsgi_pass_header uwsgi_pass_request_body \
                 uwsgi_pass_request_headers uwsgi_read_timeout uwsgi_request_buffering \
                 uwsgi_request_dynamic uwsgi_send_timeout uwsgi_socket_keepalive \
                 uwsgi_socket_rcvbuf uwsgi_socket_sndbuf uwsgi_ssl_certificate \
                 uwsgi_ssl_certificate_cache uwsgi_ssl_certificate_key uwsgi_ssl_ciphers \
                 uwsgi_ssl_conf_command uwsgi_ssl_crl uwsgi_ssl_key_log uwsgi_ssl_name \
                 uwsgi_ssl_password_file uwsgi_ssl_protocols uwsgi_ssl_server_name \
                 uwsgi_ssl_session_reuse uwsgi_ssl_trusted_certificate uwsgi_ssl_verify \
                 uwsgi_ssl_verify_depth uwsgi_store uwsgi_store_access uwsgi_temp_file_write_size \
                 uwsgi_temp_path valid_referers variables_hash_bucket_size variables_hash_max_size \
                 worker_aio_requests worker_connections worker_cpu_affinity worker_priority \
                 worker_processes worker_rlimit_core worker_rlimit_nofile worker_shutdown_timeout \
                 working_directory xclient xml_entities xml_external_entities xslt_last_modified \
                 xslt_param xslt_string_param xslt_stylesheet xslt_types zone zone_sync \
                 zone_sync_buffers zone_sync_connect_retry_interval zone_sync_connect_timeout \
                 zone_sync_interval zone_sync_recv_buffer_size zone_sync_server zone_sync_ssl \
                 zone_sync_ssl_certificate zone_sync_ssl_certificate_key zone_sync_ssl_ciphers \
                 zone_sync_ssl_conf_command zone_sync_ssl_crl zone_sync_ssl_name \
                 zone_sync_ssl_password_file zone_sync_ssl_protocols zone_sync_ssl_server_name \
                 zone_sync_ssl_trusted_certificate zone_sync_ssl_verify zone_sync_ssl_verify_depth \
                 zone_sync_timeout",
            ),
        ],
    },
    Language {
        names: "cmake",
        folds: true,
        scan: configured::cmake,
        start: 0,
        words: &[
            (
                b'c',
                "else elseif endif if",
            ),
            (
                b'r',
                "endforeach endwhile foreach while",
            ),
            (
                b'U',
                "add_compile_definitions add_compile_options add_custom_command add_custom_rule \
                 add_custom_target add_definitions add_dependencies add_executable add_library \
                 add_link_options add_subdirectory add_test aux_source_directory block break \
                 build_command build_name cmake_diagnostic cmake_file_api \
                 cmake_host_system_information cmake_instrumentation cmake_language \
                 cmake_minimum_required cmake_parse_arguments cmake_path cmake_pkg_config \
                 cmake_policy configure_file continue create_test_sourcelist ctest_build \
                 ctest_configure ctest_coverage ctest_empty_binary_directory ctest_memcheck \
                 ctest_read_custom_files ctest_run_script ctest_sleep ctest_start ctest_submit \
                 ctest_test ctest_update ctest_upload define_property discover_tests \
                 enable_language enable_testing endblock endfunction endmacro exec_program \
                 execute_process export export_library_dependencies file find_file find_library \
                 find_package find_path find_program fltk_wrap_ui function get_cmake_property \
                 get_directory_property get_filename_component get_property \
                 get_source_file_property get_target_property get_test_property include \
                 include_directories include_external_msproject include_guard \
                 include_regular_expression install install_files install_programs install_targets \
                 link_directories link_libraries list load_cache load_command macro make_directory \
                 mark_as_advanced math message option output_required_files project qt_wrap_cpp \
                 qt_wrap_ui remove remove_definitions return separate_arguments set \
                 set_directory_properties set_property set_source_files_properties \
                 set_target_properties set_tests_properties site_name source_group string \
                 subdir_depends subdirs target_compile_definitions target_compile_features \
                 target_compile_options target_include_directories target_link_directories \
                 target_link_libraries target_link_options target_precompile_headers \
                 target_sources try_compile try_run unset use_mangled_mesa utility_source \
                 variable_requires variable_watch write_file",
            ),
        ],
    },
    Language {
        names: "-",
        folds: false,
        scan: configured::cmake,
        start: 0,
        words: &[
            (
                b'I',
                "AIX ANDROID APPLE BORLAND BSD BUILD_SHARED_LIBS BUILD_TESTING CACHE CYGWIN ENV \
                 EXECUTABLE_OUTPUT_PATH GHSMULTI IOS LIBRARY_OUTPUT_PATH LINUX MINGW MSVC MSVC10 \
                 MSVC11 MSVC12 MSVC14 MSVC60 MSVC70 MSVC71 MSVC80 MSVC90 MSVC_IDE \
                 MSVC_TOOLSET_VERSION MSVC_VERSION MSYS PROJECT_BINARY_DIR PROJECT_COMPAT_VERSION \
                 PROJECT_DESCRIPTION PROJECT_HOMEPAGE_URL PROJECT_IS_TOP_LEVEL PROJECT_NAME \
                 PROJECT_SOURCE_DIR PROJECT_SPDX_LICENSE PROJECT_VERSION PROJECT_VERSION_MAJOR \
                 PROJECT_VERSION_MINOR PROJECT_VERSION_PATCH PROJECT_VERSION_TWEAK UNIX WASI WIN32 \
                 WINCE WINDOWS_PHONE WINDOWS_STORE XCODE XCODE_VERSION",
            ),
            (
                b'K',
                "AND ANGLE ARGS BOOL BUILD_INTERFACE BUILD_LOCAL_INTERFACE COMMA COMMAND_CONFIG \
                 COMPILE_FEATURES COMPILE_LANGUAGE COMPILE_LANG_AND_ID COMPILE_ONLY CONFIG \
                 CONFIGURATION CUDA_COMPILER_FRONTEND_VARIANT CUDA_COMPILER_ID \
                 CUDA_COMPILER_LINKER_FRONTEND_VARIANT CUDA_COMPILER_LINKER_ID \
                 CUDA_COMPILER_VERSION CXX_COMPILER_FRONTEND_VARIANT CXX_COMPILER_ID \
                 CXX_COMPILER_LINKER_FRONTEND_VARIANT CXX_COMPILER_LINKER_ID CXX_COMPILER_VERSION \
                 C_COMPILER_FRONTEND_VARIANT C_COMPILER_ID C_COMPILER_LINKER_FRONTEND_VARIANT \
                 C_COMPILER_LINKER_ID C_COMPILER_VERSION DEVICE_LINK DIRECTORY_PROPERTY EQUAL \
                 FILE_SET_EXISTS FILE_SET_PROPERTY FILTER GENEX_EVAL GLOBAL_PROPERTY \
                 HIP_COMPILER_FRONTEND_VARIANT HIP_COMPILER_ID \
                 HIP_COMPILER_LINKER_FRONTEND_VARIANT HIP_COMPILER_LINKER_ID HIP_COMPILER_VERSION \
                 HOST_LINK IF INSTALL_INTERFACE INSTALL_PREFIX IN_LIST \
                 ISPC_COMPILER_FRONTEND_VARIANT ISPC_COMPILER_ID ISPC_COMPILER_VERSION JOIN \
                 LINK_GROUP LINK_LANGUAGE LINK_LANG_AND_ID LINK_LIBRARY LINK_ONLY LIST LOWER_CASE \
                 MAKE_C_IDENTIFIER NOT OBJCXX_COMPILER_FRONTEND_VARIANT OBJCXX_COMPILER_ID \
                 OBJCXX_COMPILER_LINKER_FRONTEND_VARIANT OBJCXX_COMPILER_LINKER_ID \
                 OBJCXX_COMPILER_VERSION OBJC_COMPILER_FRONTEND_VARIANT OBJC_COMPILER_ID \
                 OBJC_COMPILER_LINKER_FRONTEND_VARIANT OBJC_COMPILER_LINKER_ID \
                 OBJC_COMPILER_VERSION OR OUTPUT_CONFIG PATH PATH_EQUAL PLATFORM_ID QUOTE \
                 REMOVE_DUPLICATES RULE_PROPERTY SEMICOLON SHELL_PATH SOURCE_EXISTS \
                 SOURCE_PROPERTY STREQUAL STRGREATER STRGREATER_EQUAL STRING STRLESS STRLESS_EQUAL \
                 SYCL_COMPILER_LINKER_FRONTEND_VARIANT SYCL_COMPILER_LINKER_ID \
                 TARGET_BUNDLE_CONTENT_DIR TARGET_BUNDLE_DIR TARGET_BUNDLE_DIR_NAME TARGET_EXISTS \
                 TARGET_FILE TARGET_FILE_BASE_NAME TARGET_FILE_DIR TARGET_FILE_NAME \
                 TARGET_FILE_PREFIX TARGET_FILE_SUFFIX TARGET_GENEX_EVAL TARGET_IMPORT_FILE \
                 TARGET_IMPORT_FILE_BASE_NAME TARGET_IMPORT_FILE_DIR TARGET_IMPORT_FILE_NAME \
                 TARGET_IMPORT_FILE_PREFIX TARGET_IMPORT_FILE_SUFFIX TARGET_INTERMEDIATE_DIR \
                 TARGET_LINKER_FILE TARGET_LINKER_FILE_BASE_NAME TARGET_LINKER_FILE_DIR \
                 TARGET_LINKER_FILE_NAME TARGET_LINKER_FILE_PREFIX TARGET_LINKER_FILE_SUFFIX \
                 TARGET_LINKER_IMPORT_FILE TARGET_LINKER_IMPORT_FILE_BASE_NAME \
                 TARGET_LINKER_IMPORT_FILE_DIR TARGET_LINKER_IMPORT_FILE_NAME \
                 TARGET_LINKER_IMPORT_FILE_PREFIX TARGET_LINKER_IMPORT_FILE_SUFFIX \
                 TARGET_LINKER_LIBRARY_FILE TARGET_LINKER_LIBRARY_FILE_BASE_NAME \
                 TARGET_LINKER_LIBRARY_FILE_DIR TARGET_LINKER_LIBRARY_FILE_NAME \
                 TARGET_LINKER_LIBRARY_FILE_PREFIX TARGET_LINKER_LIBRARY_FILE_SUFFIX TARGET_NAME \
                 TARGET_NAME_IF_EXISTS TARGET_OBJECTS TARGET_PDB_FILE TARGET_PDB_FILE_BASE_NAME \
                 TARGET_PDB_FILE_DIR TARGET_PDB_FILE_NAME TARGET_POLICY TARGET_PROPERTY \
                 TARGET_RUNTIME_DLLS TARGET_RUNTIME_DLL_DIRS TARGET_SONAME_FILE \
                 TARGET_SONAME_FILE_DIR TARGET_SONAME_FILE_NAME TARGET_SONAME_IMPORT_FILE \
                 TARGET_SONAME_IMPORT_FILE_DIR TARGET_SONAME_IMPORT_FILE_NAME UPPER_CASE \
                 VERSION_EQUAL VERSION_GREATER VERSION_GREATER_EQUAL VERSION_LESS \
                 VERSION_LESS_EQUAL",
            ),
        ],
    },
    Language {
        names: "terraform hcl",
        folds: false,
        scan: configured::terraform,
        start: 0,
        words: &[
            (
                b'Y',
                "any bool list map number object set string tuple",
            ),
            (
                b'B',
                "false true",
            ),
            (
                b'K',
                "null",
            ),
            (
                b'r',
                "for in",
            ),
            (
                b'c',
                "if",
            ),
        ],
    },
    Language {
        names: "qf",
        folds: false,
        scan: markup::places,
        start: 0,
        words: &[],
    },
];
