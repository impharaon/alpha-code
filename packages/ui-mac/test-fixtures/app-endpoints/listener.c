// DESIGN-connector-local-reach §5: an app's bundled program that opens a bridge — one loopback TCP port and one local socket —
// then reports "<pid> <port>" to argv[1] and waits to be killed. app-endpoints.test.ts builds it into a test .app bundle and
// runs it two ways: as Code Puppy's child (the assistant running the app's bundled binary) and through LaunchServices.
#include <arpa/inet.h>
#include <netinet/in.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>

int main(int argc, char **argv) {
  if (argc != 3) return 2;
  int tcp = socket(AF_INET, SOCK_STREAM, 0);
  struct sockaddr_in address = {0};
  address.sin_family = AF_INET;
  address.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
  socklen_t length = sizeof address;
  if (tcp < 0 || bind(tcp, (struct sockaddr *)&address, sizeof address) != 0 || listen(tcp, 4) != 0 || getsockname(tcp, (struct sockaddr *)&address, &length) != 0) return 3;
  int local = socket(AF_UNIX, SOCK_STREAM, 0);
  struct sockaddr_un path = {0};
  path.sun_family = AF_UNIX;
  if (strlen(argv[2]) >= sizeof path.sun_path) return 4;
  strcpy(path.sun_path, argv[2]);
  unlink(argv[2]);
  if (local < 0 || bind(local, (struct sockaddr *)&path, sizeof path) != 0 || listen(local, 4) != 0) return 5;
  char pending[1024];
  snprintf(pending, sizeof pending, "%s.pending", argv[1]);
  FILE *report = fopen(pending, "w");
  if (!report) return 6;
  fprintf(report, "%d %d\n", (int)getpid(), (int)ntohs(address.sin_port));
  fclose(report);
  rename(pending, argv[1]);
  for (;;) pause();
}
