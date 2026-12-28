// Logs every announcement the process posts. clang -dynamiclib -framework AppKit said.m -o said.dylib
#import <AppKit/AppKit.h>
static FILE *out(void) { static FILE *f; if (!f) { const char *p = getenv("SAID_LOG"); f = p ? fopen(p, "a") : stdout; } return f; }
static void post(id e, NSAccessibilityNotificationName n, NSDictionary *i) {
  if ([n isEqualToString:NSAccessibilityAnnouncementRequestedNotification])
    fprintf(out(), "  SAID \"%s\" priority %s\n", [i[NSAccessibilityAnnouncementKey] UTF8String], [[i[NSAccessibilityPriorityKey] description] UTF8String]), fflush(out());
  NSAccessibilityPostNotificationWithUserInfo(e, n, i);
}
__attribute__((used, section("__DATA,__interpose"))) static struct { const void *a, *b; } t[] = {{(void *)post, (void *)NSAccessibilityPostNotificationWithUserInfo}};
__attribute__((constructor)) static void on(void) { fprintf(out(), "logger in %s\n", getprogname()); fflush(out()); }
