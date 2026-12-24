//! The codes of ISO 4217, ISO 3166-1, and ISO 639 that a source may use.

/// Names of currencies.
pub const CURRENCIES: &str = "\
    AED AFN ALL AMD ANG AOA ARS AUD AWG AZN BAM BBD BDT BGN BHD BIF BMD BND \
    BOB BRL BSD BTN BWP BYR BZD CAD CDF CHF CLP CNY COP CRC CUP CVE CYP CZK \
    DJF DKK DOP DZD EEK EGP ERN ETB EUR FJD FKP GBP GEL GHS GIP GMD GNF GTQ \
    GYD HKD HNL HRK HTG HUF IDR ILS INR IQD IRR ISK JMD JOD JPY KES KGS KHR \
    KMF KPW KRW KWD KYD KZT LAK LBP LKR LRD LSL LTL LVL LYD MAD MDL MGA MKD \
    MMK MNT MOP MRO MTL MUR MVR MWK MXN MYR MZN NAD NGN NIO NOK NPR NZD OMR \
    PAB PEN PGK PHP PKR PLN PYG QAR RON RSD RUB RWF SAR SBD SCR SDG SEK SGD \
    SHP SLL SOS SRD SSP STD SVC SYP SZL THB TJS TMM TND TOP TRY TTD TWD TZS \
    UAH UGX USD UYU UZS VEF VND VUV WST XAF XCD XDR XOF XPF YER ZAR ZMW ZWD";

/// Countries: the codes of two and three letters, and the number.
const COUNTRIES: &str = "\
    AD AND 020, AE ARE 784, AF AFG 004, AG ATG 028, AI AIA 660, AL ALB 008, \
    AM ARM 051, AN ANT 530, AO AGO 024, AQ ATA 010, AR ARG 032, AS ASM 016, \
    AT AUT 040, AU AUS 036, AW ABW 533, AX ALA 248, AZ AZE 031, BA BIH 070, \
    BB BRB 052, BD BGD 050, BE BEL 056, BF BFA 854, BG BGR 100, BH BHR 048, \
    BI BDI 108, BJ BEN 204, BL BLM 652, BM BMU 060, BN BRN 096, BO BOL 068, \
    BQ BES 535, BR BRA 076, BS BHS 044, BT BTN 064, BV BVT 074, BW BWA 072, \
    BY BLR 112, BZ BLZ 084, CA CAN 124, CC CCK 166, CD COD 180, CF CAF 140, \
    CG COG 178, CH CHE 756, CI CIV 384, CK COK 184, CL CHL 152, CM CMR 120, \
    CN CHN 156, CO COL 170, CR CRI 188, CU CUB 192, CV CPV 132, CW CUW 531, \
    CX CXR 162, CY CYP 196, CZ CZE 203, DE DEU 276, DJ DJI 262, DK DNK 208, \
    DM DMA 212, DO DOM 214, DZ DZA 012, EC ECU 218, EE EST 233, EG EGY 818, \
    EH ESH 732, ER ERI 232, ES ESP 724, ET ETH 231, FI FIN 246, FJ FJI 242, \
    FK FLK 238, FM FSM 583, FO FRO 234, FR FRA 250, GA GAB 266, GB GBR 826, \
    GD GRD 308, GE GEO 268, GF GUF 254, GG GGY 831, GH GHA 288, GI GIB 292, \
    GL GRL 304, GM GMB 270, GN GIN 324, GP GLP 312, GQ GNQ 226, GR GRC 300, \
    GS SGS 239, GT GTM 320, GU GUM 316, GW GNB 624, GY GUY 328, HK HKG 344, \
    HM HMD 334, HN HND 340, HR HRV 191, HT HTI 332, HU HUN 348, ID IDN 360, \
    IE IRL 372, IL ISR 376, IM IMN 833, IN IND 356, IO IOT 086, IQ IRQ 368, \
    IR IRN 364, IS ISL 352, IT ITA 380, JE JEY 832, JM JAM 388, JO JOR 400, \
    JP JPN 392, KE KEN 404, KG KGZ 417, KH KHM 116, KI KIR 296, KM COM 174, \
    KN KNA 659, KP PRK 408, KR KOR 410, KW KWT 414, KY CYM 136, KZ KAZ 398, \
    LA LAO 418, LB LBN 422, LC LCA 662, LI LIE 438, LK LKA 144, LR LBR 430, \
    LS LSO 426, LT LTU 440, LU LUX 442, LV LVA 428, LY LBY 434, MA MAR 504, \
    MC MCO 492, MD MDA 498, ME MNE 499, MF MAF 663, MG MDG 450, MH MHL 584, \
    MK MKD 807, ML MLI 466, MM MMR 104, MN MNG 496, MO MAC 446, MP MNP 580, \
    MQ MTQ 474, MR MRT 478, MS MSR 500, MT MLT 470, MU MUS 480, MV MDV 462, \
    MW MWI 454, MX MEX 484, MY MYS 458, MZ MOZ 508, NA NAM 516, NC NCL 540, \
    NE NER 562, NF NFK 574, NG NGA 566, NI NIC 558, NL NLD 528, NO NOR 578, \
    NP NPL 524, NR NRU 520, NU NIU 570, NZ NZL 554, OM OMN 512, PA PAN 591, \
    PE PER 604, PF PYF 258, PG PNG 598, PH PHL 608, PK PAK 586, PL POL 616, \
    PM SPM 666, PN PCN 612, PR PRI 630, PS PSE 275, PT PRT 620, PW PLW 585, \
    PY PRY 600, QA QAT 634, RE REU 638, RO ROU 642, RS SRB 688, RU RUS 643, \
    RW RWA 646, SA SAU 682, SB SLB 090, SC SYC 690, SD SDN 729, SE SWE 752, \
    SG SGP 702, SH SHN 654, SI SVN 705, SJ SJM 744, SK SVK 703, SL SLE 694, \
    SM SMR 674, SN SEN 686, SO SOM 706, SR SUR 740, SS SSD 728, ST STP 678, \
    SV SLV 222, SX SXM 534, SY SYR 760, SZ SWZ 748, TC TCA 796, TD TCD 148, \
    TF ATF 260, TG TGO 768, TH THA 764, TJ TJK 762, TK TKL 772, TL TLS 626, \
    TM TKM 795, TN TUN 788, TO TON 776, TR TUR 792, TT TTO 780, TV TUV 798, \
    TW TWN 158, TZ TZA 834, UA UKR 804, UG UGA 800, UM UMI 581, US USA 840, \
    UY URY 858, UZ UZB 860, VA VAT 336, VC VCT 670, VE VEN 862, VG VGB 092, \
    VI VIR 850, VN VNM 704, VU VUT 548, WF WLF 876, WS WSM 882, YE YEM 887, \
    YT MYT 175, ZA ZAF 710, ZM ZMB 894, ZW ZWE 716";

/// Languages with a code of two letters, and their terminology codes.
const LANGUAGES: &str = "\
    aa aar, ab abk, ae ave, af afr, ak aka, am amh, an arg, ar ara, as asm, \
    av ava, ay aym, az aze, ba bak, be bel, bg bul, bh bih, bi bis, bm bam, \
    bn ben, bo bod, br bre, bs bos, ca cat, ce che, ch cha, co cos, cr cre, \
    cs ces, cu chu, cv chv, cy cym, da dan, de deu, dv div, dz dzo, ee ewe, \
    el ell, en eng, eo epo, es spa, et est, eu eus, fa fas, ff ful, fi fin, \
    fj fij, fo fao, fr fra, fy fry, ga gle, gd gla, gl glg, gn grn, gu guj, \
    gv glv, ha hau, he heb, hi hin, ho hmo, hr hrv, ht hat, hu hun, hy hye, \
    hz her, ia ina, id ind, ie ile, ig ibo, ii iii, ik ipk, io ido, is isl, \
    it ita, iu iku, ja jpn, jv jav, ka kat, kg kon, ki kik, kj kua, kk kaz, \
    kl kal, km khm, kn kan, ko kor, kr kau, ks kas, ku kur, kv kom, kw cor, \
    ky kir, la lat, lb ltz, lg lug, li lim, ln lin, lo lao, lt lit, lu lub, \
    lv lav, mg mlg, mh mah, mi mri, mk mkd, ml mal, mn mon, mo mol, mr mar, \
    ms msa, mt mlt, my mya, na nau, nb nob, nd nde, ne nep, ng ndo, nl nld, \
    nn nno, no nor, nr nbl, nv nav, ny nya, oc oci, oj oji, om orm, or ori, \
    os oss, pa pan, pi pli, pl pol, ps pus, pt por, qu que, rm roh, rn run, \
    ro ron, ru rus, rw kin, sa san, sc srd, sd snd, se sme, sg sag, si sin, \
    sk slk, sl slv, sm smo, sn sna, so som, sq sqi, sr srp, ss ssw, st sot, \
    su sun, sv swe, sw swa, ta tam, te tel, tg tgk, th tha, ti tir, tk tuk, \
    tl tgl, tn tsn, to ton, tr tur, ts tso, tt tat, tw twi, ty tah, ug uig, \
    uk ukr, ur urd, uz uzb, ve ven, vi vie, vo vol, wa wln, wo wol, xh xho, \
    yi yid, yo yor, za zha, zh zho, zu zul";

/// Terminology codes of languages without a code of two letters.
const MORE_LANGUAGES: &str = "\
    ace ach ada ady afa afh agr ain akk ale alg alt ang anp apa arc arn arp \
    art arw ary ast ath aus awa bad bai bal ban bas bat bej bem \
    ber bhb bho bik bin bla bnt bra brx btk bua bug byn cad cai car cau cdo \
    ceb cel cgg chb chg chk chm chn cho chp chr chy cjy ckb cmc cmn cop cpe \
    cpf cpp cpx crh crp csb cus czh czo dak dar day del den dgr din doi dra \
    dsb dua dum dyu efi egy eka elx enm ewo fan fat fil fiu fon frm fro frr \
    frs fur gaa gan gay gba gbm gem gez gil glk gmh goh gon gor got grb grc \
    gsw gwi hai hak haw hif hil him hit hmn hne hsb hsn hup iba ijo ilo inc \
    ine inh ira iro jbo jpr jrb kaa kab kac kam kar kaw kbd kha khi kho kmb \
    kok kos kpe krc krl kro kru kum kut lad lah lam lez lij lol loz ltg lua \
    lui lun luo lus lzh mad mag mai mak man map mas mdf mdr men mfe mga mhr \
    mic min miq mis mjw mkh mnc mni mno mnp mnw moh mos mul mun mus mwl mwr \
    myn myv nah nai nan nap nds new nhn nia nic niu nog non nqo nso nub nwc \
    nym nyn nyo nzi osa ota oto paa pag pal pam pap pau peo phi phn pon pra \
    pro quz raj rap rar rif roa rom rup sad sah sai sal sam sas sat scn sco \
    sel sem sga sgn sgs shn shs sid sio sit sla sma smi smj sml smn sms snk \
    sog son srn srr ssa ssy suk sus sux syc syr szl tai tcy tem ter tet the \
    tig tiv tkl tlh tli tmh tog tok tpi tsi tum tup tut tvl tyv tzl udm uga \
    umb und unm vai vot wae wak wal war was wen wuu xal yao yap ypk yue yuw \
    zap zen zgh znd zun zza";

/// The codes of two and three letters of the country with a number.
pub fn country(number: u32) -> Option<(&'static str, &'static str)> {
    COUNTRIES.split(", ").find_map(|entry| {
        let (codes, code) = entry.rsplit_once(' ')?;
        (code.parse() == Ok(number)).then(|| codes.split_once(' '))?
    })
}

/// The languages with a code of two letters, and the terminology codes of each.
fn languages() -> impl Iterator<Item = (&'static str, &'static str)> {
    LANGUAGES
        .split(", ")
        .chain(["ay ayc", "az azb", "az azj"])
        .filter_map(|entry| entry.split_once(' '))
}

/// The code of two letters of a terminology code. It is empty for a language
/// that has none.
pub fn language(term: &str) -> Option<&'static str> {
    languages()
        .find_map(|(two, code)| (code == term).then_some(two))
        .or_else(|| {
            MORE_LANGUAGES
                .split(' ')
                .any(|code| code == term)
                .then_some("")
        })
}

/// Whether a code of two letters is one of a language.
pub fn is_language(two: &str) -> bool {
    languages().any(|(code, _)| code == two)
}
