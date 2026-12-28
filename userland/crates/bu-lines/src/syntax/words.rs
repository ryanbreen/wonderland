//! The words of each language, by their kinds. The names of a list that only a scanner asks for
//! are "-".
use super::{code, markup, perl, shell, typed, vim, Language};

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

pub(super) const LANGUAGES: [Language; 35] = [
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
        names: "dosini ini gitconfig editorconfig",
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
];
