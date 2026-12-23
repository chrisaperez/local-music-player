#!/bin/sh
# Times an EMPTY native macOS window (no app code): the launch time no app on this
# Mac can go much below. Milliseconds since the process started, 10 runs.
set -e
d=$(mktemp -d); trap 'rm -rf "$d"' EXIT
cat > "$d/w.m" <<'EOF'
#import <Cocoa/Cocoa.h>
#import <QuartzCore/QuartzCore.h>
#include <libproc.h>
#include <sys/time.h>
static void stamp(const char*l){struct proc_bsdinfo i;proc_pidinfo(getpid(),PROC_PIDTBSDINFO,0,&i,sizeof i);struct timeval t;gettimeofday(&t,0);
printf("%s %.0f  ",l,(t.tv_sec-(double)i.pbi_start_tvsec)*1000.0+(t.tv_usec-(double)i.pbi_start_tvusec)/1000.0);}
@interface V:NSView @end
@implementation V
-(void)drawRect:(NSRect)r{static int done;[[NSColor whiteColor]set];NSRectFill(r);
 if(!done++)[CATransaction setCompletionBlock:^{stamp("first-frame");puts("");exit(0);}];}
@end
int main(){@autoreleasepool{
 stamp("main");
 [NSApplication sharedApplication];[NSApp setActivationPolicy:NSApplicationActivationPolicyRegular];
 stamp("app-ready");
 NSWindow*w=[[NSWindow alloc]initWithContentRect:NSMakeRect(100,100,1280,820) styleMask:15 backing:NSBackingStoreBuffered defer:NO];
 w.contentView=[[V alloc]initWithFrame:NSMakeRect(0,0,1280,820)];[w makeKeyAndOrderFront:nil];
 stamp("window");
 [NSApp run];
}}
EOF
clang -O2 -fobjc-arc "$d/w.m" -o "$d/w" -framework Cocoa -framework QuartzCore
for i in 1 2 3 4 5 6 7 8 9 10; do "$d/w"; done
