package lumencore

import (
	"bytes"
	"encoding/json"
	"os"
	"runtime/debug"
	"strconv"
	"sync"
	"syscall"

	"github.com/xtls/xray-core/common/platform"
	"github.com/xtls/xray-core/core"
	"github.com/xtls/xray-core/features/stats"
	"github.com/xtls/xray-core/infra/conf/serial"
	_ "github.com/xtls/xray-core/main/distro/all"
	"github.com/xtls/xray-core/transport/internet"
)

type Protector interface {
	Protect(fd int) bool
}

var (
	mu       sync.Mutex
	instance *core.Instance
	once     sync.Once

	protectMu sync.RWMutex
	protector Protector

	probeMu   sync.Mutex
	probes    = map[int]*core.Instance{}
	nextProbe int
)

func Version() string {
	return core.Version()
}

func SetProtector(p Protector) {
	protectMu.Lock()
	protector = p
	protectMu.Unlock()
	once.Do(func() {
		control := func(network, address string, c syscall.RawConn) error {
			protectMu.RLock()
			current := protector
			protectMu.RUnlock()
			if current == nil {
				return nil
			}
			return c.Control(func(fd uintptr) {
				current.Protect(int(fd))
			})
		}
		_ = internet.RegisterDialerController(control)
		_ = internet.RegisterListenerController(control)
	})
}

func SetMemoryLimit(megabytes int) {
	debug.SetGCPercent(50)
	if megabytes > 0 {
		debug.SetMemoryLimit(int64(megabytes) << 20)
	}
}

func load(config string) (*core.Config, error) {
	return serial.LoadJSONConfig(bytes.NewReader([]byte(config)))
}

// Validate builds and closes a core without starting it.
// An empty string signals success to the Android caller.
func Validate(config string, assetDir string) string {
	mu.Lock()
	defer mu.Unlock()
	_ = os.Setenv(platform.AssetLocation, assetDir)
	built, err := load(config)
	if err != nil {
		return err.Error()
	}
	server, err := core.New(built)
	if err != nil {
		return err.Error()
	}
	_ = server.Close()
	return ""
}

// Start closes the current core before loading its replacement.
// A nonpositive tunFd clears the previous tunnel descriptor.
// On failure it returns an error string and leaves no running instance.
func Start(config string, tunFd int, assetDir string) string {
	mu.Lock()
	defer mu.Unlock()
	_ = os.Setenv(platform.AssetLocation, assetDir)
	if instance != nil {
		_ = instance.Close()
		instance = nil
	}
	if tunFd > 0 {
		_ = os.Setenv(platform.TunFdKey, strconv.Itoa(tunFd))
	} else {
		_ = os.Unsetenv(platform.TunFdKey)
	}
	built, err := load(config)
	if err != nil {
		return err.Error()
	}
	server, err := core.New(built)
	if err != nil {
		return err.Error()
	}
	if err := server.Start(); err != nil {
		_ = server.Close()
		return err.Error()
	}
	instance = server
	return ""
}

func Stop() string {
	mu.Lock()
	defer mu.Unlock()
	if instance == nil {
		return ""
	}
	err := instance.Close()
	instance = nil
	if err != nil {
		return err.Error()
	}
	return ""
}

// StartProbe starts a separate core and returns its handle, or zero on failure.
// The caller must release each successful handle with StopProbe.
func StartProbe(config string, assetDir string) int {
	_ = os.Setenv(platform.AssetLocation, assetDir)
	built, err := load(config)
	if err != nil {
		return 0
	}
	server, err := core.New(built)
	if err != nil {
		return 0
	}
	if err := server.Start(); err != nil {
		_ = server.Close()
		return 0
	}
	probeMu.Lock()
	defer probeMu.Unlock()
	nextProbe++
	probes[nextProbe] = server
	return nextProbe
}

func StopProbe(id int) {
	probeMu.Lock()
	server := probes[id]
	delete(probes, id)
	probeMu.Unlock()
	if server != nil {
		_ = server.Close()
	}
}

func IsRunning() bool {
	mu.Lock()
	defer mu.Unlock()
	return instance != nil && instance.IsRunning()
}

func QueryStats(reset bool) string {
	mu.Lock()
	server := instance
	mu.Unlock()
	result := map[string]int64{"up": 0, "down": 0}
	if server != nil {
		if manager, ok := server.GetFeature(stats.ManagerType()).(stats.Manager); ok {
			collect := func(name string, counter stats.Counter) {
				var value int64
				if reset {
					value = counter.Set(0)
				} else {
					value = counter.Value()
				}
				switch {
				case hasSuffix(name, ">>>traffic>>>uplink"):
					result["up"] += value
				case hasSuffix(name, ">>>traffic>>>downlink"):
					result["down"] += value
				}
			}
			if visitor, ok := manager.(interface {
				VisitCounters(func(string, stats.Counter) bool)
			}); ok {
				visitor.VisitCounters(func(name string, counter stats.Counter) bool {
					if isProxyOutbound(name) {
						collect(name, counter)
					}
					return true
				})
			}
		}
	}
	out, _ := json.Marshal(result)
	return string(out)
}

func hasSuffix(s, suffix string) bool {
	return len(s) >= len(suffix) && s[len(s)-len(suffix):] == suffix
}

func isProxyOutbound(name string) bool {
	const prefix = "outbound>>>"
	if len(name) <= len(prefix) || name[:len(prefix)] != prefix {
		return false
	}
	rest := name[len(prefix):]
	for _, builtin := range []string{"direct>>>", "block>>>", "dns>>>"} {
		if len(rest) >= len(builtin) && rest[:len(builtin)] == builtin {
			return false
		}
	}
	return true
}
