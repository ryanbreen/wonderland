/* A PAM module that answers as its arguments say, and writes down each call.
   Written from pam_sm_authenticate(3), pam_sm_setcred(3), pam_sm_acct_mgmt(3),
   pam_sm_chauthtok(3), pam_sm_open_session(3), and pam_sm_close_session(3). */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <security/pam_modules.h>
static int answer(pam_handle_t *h, const char *call, int flags, int argc, const char **argv) {
  const char *fd = getenv("ANSWER_FD");
  const char *id = "?";
  int code = 0, i, show = 0;
  size_t n = strlen(call);
  for (i = 0; i < argc; i++) {
    if (!strncmp(argv[i], "id=", 3)) id = argv[i] + 3;
    else if (!strcmp(argv[i], "show")) show = 1;
    else if (!strncmp(argv[i], call, n) && argv[i][n] == '=') code = atoi(argv[i] + n + 1);
  }
  if (fd) {
    dprintf(atoi(fd), "%s%s/%x ", id, call, flags);
    if (show) for (i = 0; i < argc; i++) dprintf(atoi(fd), "<%s>", argv[i]);
  }
  return code;
}
#define F(name, call) int name(pam_handle_t *h, int flags, int argc, const char **argv) { return answer(h, call, flags, argc, argv); }
F(pam_sm_authenticate, "a")
F(pam_sm_setcred, "c")
F(pam_sm_acct_mgmt, "m")
F(pam_sm_open_session, "o")
F(pam_sm_close_session, "x")
int pam_sm_chauthtok(pam_handle_t *h, int flags, int argc, const char **argv) {
  return answer(h, flags & PAM_PRELIM_CHECK ? "p" : "k", flags, argc, argv);
}
