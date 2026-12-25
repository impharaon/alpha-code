// The program of a played application (`local_app.rs`): it listens on a port of this computer and at a socket, says
// where in the file it is given, and answers everybody who connects to the port with its number until it is ended.
//
//   listening-app <report> <socket> [<port>]     port 0, or none, for any that is free; `off` to listen nowhere
#include <arpa/inet.h>
#include <netinet/in.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>

static void say(const char *file, int port) {
  char pending[1024];
  snprintf(pending, sizeof pending, "%s.pending", file);
  FILE *report = fopen(pending, "w");
  if (!report) exit(6);
  fprintf(report, "%d %d\n", (int)getpid(), port);
  fclose(report);
  rename(pending, file);
}

int main(int argc, char **argv) {
  if (argc < 3) return 2;
  if (argc > 3 && strcmp(argv[3], "off") == 0) {
    say(argv[1], 0);
    for (;;) pause();
  }
  int tcp = socket(AF_INET, SOCK_STREAM, 0);
  struct sockaddr_in address = {0};
  address.sin_family = AF_INET;
  address.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
  address.sin_port = htons((unsigned short)(argc > 3 ? atoi(argv[3]) : 0));
  socklen_t length = sizeof address;
  if (tcp < 0 || bind(tcp, (struct sockaddr *)&address, sizeof address) != 0 || listen(tcp, 4) != 0) return 3;
  if (getsockname(tcp, (struct sockaddr *)&address, &length) != 0) return 3;
  int local = socket(AF_UNIX, SOCK_STREAM, 0);
  struct sockaddr_un path = {0};
  path.sun_family = AF_UNIX;
  if (strlen(argv[2]) >= sizeof path.sun_path) return 4;
  strcpy(path.sun_path, argv[2]);
  unlink(argv[2]);
  if (local < 0 || bind(local, (struct sockaddr *)&path, sizeof path) != 0 || listen(local, 4) != 0) return 5;
  say(argv[1], (int)ntohs(address.sin_port));
  for (;;) {
    int peer = accept(tcp, NULL, NULL);
    if (peer < 0) continue;
    dprintf(peer, "%d\n", (int)getpid());
    close(peer);
  }
}
