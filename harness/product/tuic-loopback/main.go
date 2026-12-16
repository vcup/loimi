package main

import (
	"context"
	"crypto/tls"
	"fmt"
	"github.com/sagernet/sing-quic/tuic"
	"github.com/sagernet/sing/common/buf"
	"github.com/sagernet/sing/common/logger"
	M "github.com/sagernet/sing/common/metadata"
	N "github.com/sagernet/sing/common/network"
	T "github.com/sagernet/sing/common/tls"
	"io"
	"net"
	"os"
	"time"
)

type config struct {
	T.ServerConfig
	cfg *tls.Config
}

func (c config) Config() (*tls.Config, error) { return c.cfg, nil }
func (c config) NextProtos() []string         { return c.cfg.NextProtos }

type handler struct{}

func (handler) NewConnectionEx(_ context.Context, c net.Conn, _, d M.Socksaddr, _ N.CloseHandlerFunc) {
	defer c.Close()
	if !d.Addr.IsLoopback() {
		return
	}
	p, e := net.Dial("tcp", d.String())
	if e != nil {
		panic(e)
	}
	defer p.Close()
	go io.Copy(p, c)
	io.Copy(c, p)
}
func (handler) NewPacketConnectionEx(_ context.Context, c N.PacketConn, _, _ M.Socksaddr, _ N.CloseHandlerFunc) {
	defer c.Close()
	for {
		b := buf.NewPacket()
		d, e := c.ReadPacket(b)
		if e != nil || !d.Addr.IsLoopback() {
			b.Release()
			return
		}
		p, e := net.Dial("udp", d.String())
		if e != nil {
			panic(e)
		}
		p.SetDeadline(time.Now().Add(3 * time.Second))
		_, e = p.Write(b.Bytes())
		b.Release()
		if e != nil {
			panic(e)
		}
		b = buf.NewPacket()
		n, e := p.Read(b.FreeBytes())
		p.Close()
		if e != nil {
			panic(e)
		}
		b.Truncate(n)
		if c.WritePacket(b, d) != nil {
			return
		}
	}
}
func main() {
	if len(os.Args) != 4 || (os.Args[3] != "127.0.0.1:0" && os.Args[3] != "[::1]:0") {
		panic("expected cert, key and loopback endpoint")
	}
	cert, e := tls.LoadX509KeyPair(os.Args[1], os.Args[2])
	if e != nil {
		panic(e)
	}
	l, e := net.ListenPacket("udp", os.Args[3])
	if e != nil {
		panic(e)
	}
	s, e := tuic.NewService[int](tuic.ServiceOptions{Context: context.Background(), Logger: logger.NOP(), Handler: handler{}, UDPTimeout: time.Minute, TLSConfig: config{cfg: &tls.Config{Certificates: []tls.Certificate{cert}, NextProtos: []string{"h3"}}}})
	if e != nil {
		panic(e)
	}
	s.UpdateUsers([]int{1}, [][16]byte{{0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15}}, []string{"test"})
	if e = s.Start(l); e != nil {
		panic(e)
	}
	fmt.Println(l.LocalAddr())
	select {}
}
