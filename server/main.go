package main

import (
	"context"
	"crypto/tls"
	"fmt"
	"log"
	"net/http"
	"os"
	"time"
	"voicechat-server/config"
	"voicechat-server/handler"
	"voicechat-server/middleware"
	"voicechat-server/store"
	"voicechat-server/ws"

	"github.com/gin-gonic/gin"
	"github.com/redis/go-redis/v9"
	"golang.org/x/crypto/acme/autocert"
)

func main() {
	cfg := config.Load()
	gin.SetMode(gin.ReleaseMode)

	db, err := store.NewDB(cfg.DBHost, cfg.DBPort, cfg.DBUser, cfg.DBPass, cfg.DBName)
	if err != nil {
		log.Fatalf("database: %v", err)
	}
	if err := db.Migrate(ctx()); err != nil {
		log.Fatalf("migrate: %v", err)
	}

	rdb := redis.NewClient(&redis.Options{Addr: cfg.RedisAddr})

	authH := &handler.AuthHandler{DB: db, Cfg: cfg, Rdb: rdb}
	roomH := &handler.RoomHandler{DB: db, Cfg: cfg}
	friendH := &handler.FriendHandler{DB: db}
	msH := &handler.MediasoupHandler{Cfg: cfg, DB: db}
	healthH := &handler.HealthHandler{DB: db, Rdb: rdb}

	hub := ws.NewHub(rdb, cfg.AllowedOrigins)

	if port := os.Getenv("METRICS_PORT"); port != "" {
		mux := http.NewServeMux()
		mux.HandleFunc("GET /metrics", hub.Metrics)
		metrics := &http.Server{Addr: "127.0.0.1:" + port, Handler: mux, ReadHeaderTimeout: 5 * time.Second, WriteTimeout: 5 * time.Second}
		go func() {
			if err := metrics.ListenAndServe(); err != nil {
				log.Printf("metrics: %v", err)
			}
		}()
	}

	r := gin.New()
	r.Use(gin.LoggerWithFormatter(func(p gin.LogFormatterParams) string {
		return fmt.Sprintf("%s %s %d %v\n", p.Method, p.Request.URL.Path, p.StatusCode, p.Latency)
	}), gin.Recovery())
	r.Use(middleware.CORS(cfg.AllowedOrigins))
	r.GET("/api/health", healthH.Check)

	// React SPA static files
	r.Static("/assets", "/client/assets")
	r.StaticFile("/rnnoise.wasm", "/client/rnnoise.wasm")
	r.StaticFile("/rnnoise-processor.js", "/client/rnnoise-processor.js")

	// SPA fallback: everything else → index.html
	r.NoRoute(func(c *gin.Context) {
		if len(c.Request.URL.Path) >= 4 && c.Request.URL.Path[:4] == "/api" {
			c.JSON(http.StatusNotFound, gin.H{"error": "not found"})
			return
		}
		c.File("/client/index.html")
	})
	r.StaticFile("/", "/client/index.html")

	api := r.Group("/api")
	{
		api.POST("/register", middleware.Limit(rdb, 10), authH.Register)
		api.POST("/login", middleware.Limit(rdb, 30), authH.Login)
		api.POST("/refresh", middleware.Limit(rdb, 60), authH.Refresh)
		api.POST("/session/revoke", middleware.Limit(rdb, 60), authH.Revoke)

		auth := api.Group("", middleware.Auth(cfg.JWTSecret, rdb))
		{
			auth.POST("/logout", authH.Logout)
			auth.POST("/rooms", roomH.Create)
			auth.GET("/rooms", roomH.List)
			auth.DELETE("/rooms/:id", roomH.Delete)
			auth.POST("/rooms/:id/join", roomH.Join)
			auth.POST("/rooms/join-by-code", roomH.JoinByCode)
			auth.GET("/rooms/:id/token", msH.GetConnectionInfo)

			auth.GET("/friends", friendH.List)
			auth.POST("/friends/requests", friendH.SendRequest)
			auth.GET("/friends/requests", friendH.ListRequests)
			auth.POST("/friends/requests/:id/accept", friendH.AcceptRequest)
			auth.DELETE("/friends/requests/:id", friendH.DeleteRequest)
			auth.DELETE("/friends/:userId", friendH.Remove)
			auth.GET("/mediasoup/:id", msH.ProxyMediasoupWS)
			auth.GET("/ws/room/:id", func(c *gin.Context) {
				hub.Handle(c)
			})
		}
	}

	if cfg.Domain != "" {
		go func() {
			log.Printf("HTTP fallback on :%s", cfg.Port)
			if err := http.ListenAndServe(":"+cfg.Port, r); err != nil {
				log.Fatalf("http fallback: %v", err)
			}
		}()

		certManager := autocert.Manager{
			Prompt:     autocert.AcceptTOS,
			HostPolicy: autocert.HostWhitelist(cfg.Domain),
			Cache:      autocert.DirCache("/data/certs"),
		}

		tlsConfig := &tls.Config{
			GetCertificate: certManager.GetCertificate,
			MinVersion:     tls.VersionTLS12,
		}

		httpsSrv := &http.Server{
			Addr:      ":443",
			Handler:   r,
			TLSConfig: tlsConfig,
		}

		go func() {
			log.Printf("HTTP→HTTPS redirect on :80")
			err := http.ListenAndServe(":80", certManager.HTTPHandler(nil))
			if err != nil {
				log.Fatalf("http redirect: %v", err)
			}
		}()

		log.Printf("server starting on :443 (TLS for %s)", cfg.Domain)
		if err := httpsSrv.ListenAndServeTLS("", ""); err != nil {
			log.Fatalf("https: %v", err)
		}
	} else {
		log.Printf("server starting on :%s", cfg.Port)
		r.Run(":" + cfg.Port)
	}
}

func ctx() context.Context {
	return context.Background()
}
