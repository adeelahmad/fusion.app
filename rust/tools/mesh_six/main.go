// The real Nebula with a network of its own in userspace (its service package): dials ADDRESS with TCP, sends what
// it reads, and prints as much back. For rust/tools/mesh_interop.sh, which builds it inside Nebula's own source, so
// IPv6 inside the mesh is tried on a machine whose system has none.
//
//	nebula-six CONFIG ADDRESS < bytes > answer
package main

import (
	"context"
	"io"
	"log"
	"os"
	"time"

	"github.com/slackhq/nebula"
	"github.com/slackhq/nebula/config"
	"github.com/slackhq/nebula/logging"
	"github.com/slackhq/nebula/overlay"
	"github.com/slackhq/nebula/service"
)

func main() {
	var cfg config.C
	b, err := os.ReadFile(os.Args[1])
	if err == nil {
		err = cfg.LoadString(string(b))
	}
	if err != nil {
		log.Fatal(err)
	}
	ctrl, err := nebula.Main(&cfg, false, "fusion-test", logging.NewLogger(os.Stderr), overlay.NewUserDeviceFromConfig)
	if err != nil {
		log.Fatal(err)
	}
	svc, err := service.New(ctrl)
	if err != nil {
		log.Fatal(err)
	}
	say, err := io.ReadAll(os.Stdin)
	if err != nil {
		log.Fatal(err)
	}
	for i := 0; i < 5; i++ {
		ctx, stop := context.WithTimeout(context.Background(), 4*time.Second)
		conn, err := svc.DialContext(ctx, "tcp", os.Args[2])
		stop()
		if err != nil {
			log.Print(err)
			continue
		}
		go func() { _, _ = conn.Write(say) }()
		_ = conn.SetReadDeadline(time.Now().Add(10 * time.Second))
		if _, err := io.CopyN(os.Stdout, conn, int64(len(say))); err != nil {
			log.Fatal(err)
		}
		return
	}
	os.Exit(1)
}
