package middleware

import (
	"net/http"
	"net/url"

	"github.com/gin-gonic/gin"
)

// OriginChecker validates Origin headers for WebSocket upgrades. A non-empty
// origin must be on the allowlist; an empty allowlist only permits localhost
// development clients.
func OriginChecker(allowedOrigins []string) func(r *http.Request) bool {
	allowMap := make(map[string]bool)
	for _, o := range allowedOrigins {
		allowMap[o] = true
	}

	return func(r *http.Request) bool {
		origin := r.Header.Get("Origin")
		if origin == "" {
			return true // non-browser client (curl, proxy dials)
		}
		if allowMap[origin] {
			return true
		}
		if len(allowMap) == 0 && isLocalOrigin(origin) {
			return true // dev fallback, no allowlist configured
		}
		return false
	}
}

func isLocalOrigin(origin string) bool {
	u, err := url.Parse(origin)
	if err != nil {
		return false
	}
	h := u.Hostname()
	return h == "localhost" || h == "127.0.0.1"
}

func CORS(allowedOrigins []string) gin.HandlerFunc {
	allowMap := make(map[string]bool)
	for _, o := range allowedOrigins {
		allowMap[o] = true
	}

	return func(c *gin.Context) {
		origin := c.Request.Header.Get("Origin")
		if allowMap[origin] {
			c.Header("Access-Control-Allow-Origin", origin)
			c.Header("Access-Control-Allow-Credentials", "true")
		}
		c.Header("Access-Control-Allow-Methods", "GET,POST,PUT,PATCH,DELETE,OPTIONS")
		c.Header("Access-Control-Allow-Headers", "Authorization,Content-Type")
		if c.Request.Method == "OPTIONS" {
			c.AbortWithStatus(204)
			return
		}
		c.Next()
	}
}
