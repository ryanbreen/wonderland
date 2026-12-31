/* The kernel of the ethtool suite. A container has no network device to ask about, so this
 * library, which /etc/ld.so.preload names, stands between the reference and the kernel. It
 * acts in a program named ethtool whose current directory has a file `kernel`, and answers its
 * generic and routing netlink messages (netlink(7)) and its SIOCETHTOOL requests (ioctl(2))
 * from that file, whose lines userland/crates/bu-netcfg/README.md describes. A request that the
 * file lacks is refused as not supported. What the kernel sends by itself comes from the file
 * `events`, a message on each line, and the program ends with it. */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/uio.h>
#include <unistd.h>

enum { FILES = 64, PORT = 0x8946, HEADER = 16, NAME = 16 };

struct exchange {
    long protocol;
    unsigned char *request, *answer;
    size_t asked, answered;
    int used;
    struct exchange *next;
};
static struct exchange *exchanges;
static FILE *events;
static int active = -1;
/* What each netlink socket still has to read: datagrams, each after its length. */
static struct { int fake, protocol, event; unsigned char *data; size_t size, at; uint32_t sequence, port; } sockets[FILES];

static void *next(const char *name) { return dlsym(RTLD_NEXT, name); }

static size_t unhex(const char *text, unsigned char **out) {
    size_t n = strspn(text, "0123456789abcdef") / 2;
    *out = malloc(n + 1);
    for (size_t i = 0; i < n; i++) sscanf(text + 2 * i, "%2hhx", *out + i);
    return n;
}

static int on(void) {
    if (active >= 0) return active;
    active = 0;
    FILE *file;
    if (strcmp(program_invocation_short_name, "ethtool") || !(file = fopen("kernel", "re"))) return 0;
    char *line = NULL;
    size_t room = 0;
    struct exchange **end = &exchanges, *last = NULL;
    while (getline(&line, &room, file) > 0) {
        if (*line == '<' && last) {
            unsigned char *part;
            size_t n = unhex(line + 2, &part);
            last->answer = realloc(last->answer, last->answered + n + 1);
            memcpy(last->answer + last->answered, part, n);
            last->answered += n;
            free(part);
        } else if (*line == '>' || *line == '?') {
            char *hex;
            last = *end = calloc(1, sizeof *last);
            end = &last->next;
            last->protocol = strtol(line + 2, &hex, 10);
            last->asked = unhex(hex + 1, &last->request);
        }
    }
    free(line);
    fclose(file);
    events = fopen("events", "re");
    return active = 1;
}

/* The first unused exchange with this request, or else the last one. */
static struct exchange *find(long protocol, const unsigned char *request, size_t size) {
    struct exchange *found = NULL;
    for (struct exchange *e = exchanges; e; e = e->next)
        if (e->protocol == protocol && e->asked == size && !memcmp(e->request, request, size) && (!found || found->used))
            found = e;
    if (found) found->used = 1;
    return found;
}

static int fake(int fd) { return fd >= 0 && fd < FILES && sockets[fd].fake; }

int socket(int family, int type, int protocol) {
    int fd = ((int (*)(int, int, int))next("socket"))(family, type, protocol);
    if (fd >= 0 && fd < FILES) {
        free(sockets[fd].data);
        memset(&sockets[fd], 0, sizeof sockets[fd]);
        sockets[fd].fake = on() && family == AF_NETLINK;
        sockets[fd].protocol = protocol;
    }
    return fd;
}

int close(int fd) {
    if (fake(fd)) sockets[fd].fake = 0;
    return ((int (*)(int))next("close"))(fd);
}

/* A multicast group that this kernel need not have. */
int setsockopt(int fd, int level, int option, const void *value, socklen_t size) {
    if (fake(fd)) return 0;
    return ((int (*)(int, int, int, const void *, socklen_t))next("setsockopt"))(fd, level, option, value, size);
}

static void queue(int fd, const void *data, uint32_t size) {
    sockets[fd].data = realloc(sockets[fd].data, sockets[fd].size + size + 4);
    memcpy(sockets[fd].data + sockets[fd].size, &size, 4);
    memcpy(sockets[fd].data + sockets[fd].size + 4, data, size);
    sockets[fd].size += size + 4;
}

static ssize_t asked(int fd, const struct iovec *parts, size_t count) {
    unsigned char request[1 << 16];
    size_t size = 0;
    for (size_t i = 0; i < count && size + parts[i].iov_len <= sizeof request; size += parts[i++].iov_len)
        memcpy(request + size, parts[i].iov_base, parts[i].iov_len);
    struct { uint16_t family, pad; uint32_t port, groups; } own = {0};
    socklen_t length = sizeof own;
    getsockname(fd, (struct sockaddr *)&own, &length);
    sockets[fd].port = own.port;
    sockets[fd].event = 0;
    memcpy(&sockets[fd].sequence, request + 8, 4);
    /* A transcript has 1 for each sequence number, and 0 for each port. */
    uint32_t blank[2] = {1, 0};
    memcpy(request + 8, blank, 8);
    struct exchange *e = find(sockets[fd].protocol, request, size);
    if (!e) {
        struct { uint32_t size; uint16_t kind, flags; uint32_t sequence, port; int32_t error; unsigned char copy[HEADER]; }
            refusal = {sizeof refusal, 2, 0x100, 1, 0, -EOPNOTSUPP, {0}};
        memcpy(refusal.copy, request, HEADER);
        queue(fd, &refusal, sizeof refusal);
        return size;
    }
    for (size_t at = 0; at + HEADER <= e->answered;) {
        uint32_t n;
        memcpy(&n, e->answer + at, 4);
        if (n < HEADER || n > e->answered - at) break;
        queue(fd, e->answer + at, n);
        at += (n + 3) & ~3u;
    }
    return size;
}

ssize_t sendmsg(int fd, const struct msghdr *message, int flags) {
    if (fake(fd)) return asked(fd, message->msg_iov, message->msg_iovlen);
    return ((ssize_t (*)(int, const struct msghdr *, int))next("sendmsg"))(fd, message, flags);
}
ssize_t sendto(int fd, const void *data, size_t size, int flags, const struct sockaddr *to, socklen_t length) {
    struct iovec part = {(void *)data, size};
    if (fake(fd)) return asked(fd, &part, 1);
    return ((ssize_t (*)(int, const void *, size_t, int, const struct sockaddr *, socklen_t))next("sendto"))(
        fd, data, size, flags, to, length);
}
ssize_t send(int fd, const void *data, size_t size, int flags) {
    if (fake(fd)) return sendto(fd, data, size, flags, NULL, 0);
    return ((ssize_t (*)(int, const void *, size_t, int))next("send"))(fd, data, size, flags);
}

ssize_t recvmsg(int fd, struct msghdr *message, int flags) {
    if (!fake(fd)) return ((ssize_t (*)(int, struct msghdr *, int))next("recvmsg"))(fd, message, flags);
    if (sockets[fd].at == sockets[fd].size) {
        char *line = NULL;
        size_t room = 0;
        unsigned char *event;
        if (!events || getline(&line, &room, events) <= 0) exit(0);
        size_t n = unhex(line, &event);
        queue(fd, event, n);
        sockets[fd].event = 1;
        free(event);
        free(line);
    } else if (!sockets[fd].event) {
        memcpy(sockets[fd].data + sockets[fd].at + 12, &sockets[fd].sequence, 4);
        memcpy(sockets[fd].data + sockets[fd].at + 16, &sockets[fd].port, 4);
    }
    uint32_t n;
    memcpy(&n, sockets[fd].data + sockets[fd].at, 4);
    size_t left = n;
    unsigned char *from = sockets[fd].data + sockets[fd].at + 4;
    for (size_t i = 0; i < message->msg_iovlen && left; i++) {
        size_t part = left < message->msg_iov[i].iov_len ? left : message->msg_iov[i].iov_len;
        memcpy(message->msg_iov[i].iov_base, from, part);
        from += part;
        left -= part;
    }
    if (!(flags & MSG_PEEK)) sockets[fd].at += n + 4;
    if (message->msg_name && message->msg_namelen >= 12) {
        memset(message->msg_name, 0, 12);
        *(uint16_t *)message->msg_name = AF_NETLINK;
        message->msg_namelen = 12;
    }
    message->msg_controllen = 0;
    message->msg_flags = left ? MSG_TRUNC : 0;
    return flags & MSG_TRUNC ? n : n - left;
}
ssize_t recvfrom(int fd, void *data, size_t size, int flags, struct sockaddr *from, socklen_t *length) {
    if (!fake(fd))
        return ((ssize_t (*)(int, void *, size_t, int, struct sockaddr *, socklen_t *))next("recvfrom"))(
            fd, data, size, flags, from, length);
    struct iovec part = {data, size};
    struct msghdr message = {.msg_name = from, .msg_namelen = length ? *length : 0, .msg_iov = &part, .msg_iovlen = 1};
    ssize_t n = recvmsg(fd, &message, flags);
    if (length) *length = message.msg_namelen;
    return n;
}
ssize_t recv(int fd, void *data, size_t size, int flags) {
    if (fake(fd)) return recvfrom(fd, data, size, flags, NULL, NULL);
    return ((ssize_t (*)(int, void *, size_t, int))next("recv"))(fd, data, size, flags);
}

int ioctl(int fd, unsigned long number, ...) {
    va_list rest;
    va_start(rest, number);
    char *argument = va_arg(rest, char *);
    va_end(rest);
    if (number != PORT || !on())
        return ((int (*)(int, unsigned long, ...))next("ioctl"))(fd, number, argument);
    unsigned char *data;
    memcpy(&data, argument + NAME, sizeof data);
    /* The exchange of this port and command whose record agrees for longest. Not every byte of a
     * record means something, and a program may leave the others as they were. */
    struct exchange *found = NULL;
    size_t most = 0;
    for (struct exchange *e = exchanges; e; e = e->next) {
        if (e->protocol != PORT || strncmp((char *)e->request, argument, NAME)) continue;
        size_t same = 0;
        while (NAME + same < e->asked && e->request[NAME + same] == data[same]) same++;
        if (same < 4 || same < most || (same == most && !found->used)) continue;
        found = e;
        most = same;
    }
    if (found) {
        found->used = 1;
        if (found->answered == 4) {
            int32_t error;
            memcpy(&error, found->answer, 4);
            if (error > 0 && error < 4096) { errno = error; return -1; }
        }
        memcpy(data, found->answer, found->answered);
        return 0;
    }
    errno = EOPNOTSUPP;
    return -1;
}
