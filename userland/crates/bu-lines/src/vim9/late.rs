//! The functions and commands of Vim's reference manual that the editor does not have yet. A
//! function of Vim9 script can name one, and fails only where it runs that.

const FUNCTIONS: &str =
    "arglistid assert_beeps assert_nobeep autocmd_add autocmd_delete autocmd_get \
     balloon_gettext balloon_show balloon_split bindtextdomain browse browsedir ch_canread \
     ch_close ch_close_in ch_evalexpr ch_evalraw ch_getbufnr ch_getjob ch_info ch_log \
     ch_logfile ch_open ch_read ch_readblob ch_readraw ch_sendexpr ch_sendraw ch_setoptions \
     ch_status cscope_connection debugbreak diff diff_filler echoraw foreground getcellpixels \
     getcellwidths getcharmod getcharsearch getcmdcomplpat getcmdcompltype getcmdprompt \
     getfontname getimstatus getloclist getmouseshape getqflist getstacktrace gettagstack \
     interrupt job_getchannel job_info job_setoptions job_start job_status job_stop libcall \
     libcallnr lispindent listener_add listener_flush listener_remove luaeval menu_info \
     mzeval perleval popup_atcursor popup_beval popup_clear popup_close popup_create \
     popup_dialog popup_filter_menu popup_filter_yesno popup_findecho popup_findinfo \
     popup_findpreview popup_getoptions popup_getpos popup_hide popup_list popup_locate \
     popup_menu popup_move popup_notification popup_setbuf popup_setoptions popup_settext \
     popup_show prompt_getprompt prompt_setcallback prompt_setinterrupt prompt_setprompt \
     prop_add prop_add_list prop_clear prop_find prop_list prop_remove prop_type_add \
     prop_type_change prop_type_delete prop_type_get prop_type_list py3eval pyeval pyxeval \
     remote_expr remote_foreground remote_peek remote_read remote_send remote_startserver \
     rubyeval screenattr server2client serverlist setcellwidths setcharsearch setloclist \
     setqflist settagstack sign_define sign_getdefined sign_getplaced sign_jump sign_place \
     sign_placelist sign_undefine sign_unplace sign_unplacelist sound_clear sound_playevent \
     sound_playfile sound_stop soundfold spellbadword spellsuggest swapfilelist swapinfo \
     term_dumpdiff term_dumpload term_dumpwrite term_getaltscreen term_getansicolors \
     term_getattr term_getcursor term_getjob term_getline term_getscrolled term_getsize \
     term_getstatus term_gettitle term_gettty term_list term_scrape term_sendkeys \
     term_setansicolors term_setapi term_setkill term_setrestore term_setsize term_start \
     term_wait terminalprops test_alloc_fail test_autochdir test_feedinput \
     test_garbagecollect_now test_garbagecollect_soon test_getvalue test_gui_event \
     test_ignore_error test_mswin_event test_null_blob test_null_channel test_null_dict \
     test_null_function test_null_job test_null_list test_null_partial test_null_string \
     test_option_not_set test_override test_refcount test_setmouse test_settime \
     test_srand_seed test_unknown test_void windowsversion";

/// Each command with what can be left out of its name.
const COMMANDS: &str =
    "2mat[ch] 3mat[ch] P[rint] argg[lobal] argl[ocal] balt be[have] breaka[dd] breakd[el] \
     breakl[ist] cN[ext] cNf[ile] ca[bbrev] cabo[ve] cad[dbuffer] cadde[xpr] caddf[ile] \
     caf[ter] cbe[fore] cbel[ow] cbo[ttom] cb[uffer] cc ccl[ose] cdo cfd[o] cex[pr] cf[ile] \
     cfir[st] cgetb[uffer] cgete[xpr] cg[etfile] che[ckpath] chi[story] cla[st] cl[ist] \
     cn[ext] cnew[er] cnf[ile] col[der] cope[n] cp[revious] cpf[ile] cr[ewind] cs[cope] \
     cst[ag] cuna[bbrev] cw[indow] deb[ug] debugg[reedy] dif[fupdate] diffg[et] diffo[ff] \
     diffp[atch] diffpu[t] diffs[plit] difft[his] dj[ump] dli[st] ds[earch] dsp[lit] \
     echoc[onsole] echow[indow] fix[del] gr[ep] grepa[dd] gu[i] gv[im] ha[rdcopy] helpf[ind] \
     helpg[rep] ia[bbrev] ij[ump] il[ist] int[ro] ip[ut] is[earch] isp[lit] iuna[bbrev] \
     lN[ext] lNf[ile] lab[ove] lad[dexpr] laddb[uffer] laddf[ile] laf[ter] lan[guage] \
     lbe[fore] lbel[ow] lbo[ttom] lb[uffer] lcl[ose] lcs[cope] ld[o] lfd[o] lex[pr] lf[ile] \
     lfir[st] lgetb[uffer] lgete[xpr] lg[etfile] lgr[ep] lgrepa[dd] lh[elpgrep] lhi[story] ll \
     lla[st] lli[st] lmak[e] lne[xt] lnew[er] lnf[ile] loadk[eymap] lo[adview] lol[der] \
     lop[en] lp[revious] lpf[ile] lr[ewind] lt[ag] lua luad[o] luaf[ile] lv[imgrep] \
     lvimgrepa[dd] lw[indow] mak[e] mk[exrc] mks[ession] mksp[ell] mkv[imrc] mkvie[w] \
     mz[scheme] mzf[ile] nbc[lose] nb[key] nbs[tart] opt[ions] ow[nsyntax] pb[uffer] pc[lose] \
     ped[it] pe[rl] profd[el] prof[ile] pro[mptfind] promptr[epl] perld[o] pp[op] ps[earch] \
     pt[ag] ptN[ext] ptf[irst] ptj[ump] ptl[ast] ptn[ext] ptp[revious] ptr[ewind] pts[elect] \
     py3 python3 py3d[o] py3f[ile] py[thon] pyd[o] pyf[ile] pyx pythonx pyxd[o] pyxf[ile] \
     rub[y] rubyd[o] rubyf[ile] rund[o] scs[cope] sim[alt] sig[n] smi[le] spelld[ump] \
     spe[llgood] spelli[nfo] spellra[re] spellr[epall] spellu[ndo] spellw[rong] synti[me] \
     sync[bind] tcl tcld[o] tclf[ile] te[aroff] ter[minal] vim[grep] vimgrepa[dd] wi[nsize] \
     winp[os] wu[ndo] xr[estore] X Explore Hexplore Lexplore Nexplore Pexplore Rexplore \
     Sexplore Texplore Vexplore Ntree Nread Nwrite Nsource TOhtml Vimuntar";

pub(super) fn has_function(name: &[u8]) -> bool {
    FUNCTIONS.split(' ').any(|own| own.as_bytes() == name)
}
pub(super) fn has_command(name: &[u8]) -> bool {
    COMMANDS.split(' ').any(|own| {
        let (least, more) = own.split_once('[').unwrap_or((own, ""));
        let more = more.trim_end_matches(']').as_bytes();
        name.strip_prefix(least.as_bytes())
            .is_some_and(|rest| more.starts_with(rest))
    })
}
