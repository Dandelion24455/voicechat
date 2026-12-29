package middleware

import (
	"net/http"
	"strconv"
	"strings"
	"time"

	"github.com/gin-gonic/gin"
	"github.com/golang-jwt/jwt/v5"
	"github.com/redis/go-redis/v9"
)

func Unavailable(c *gin.Context) {
	c.AbortWithStatusJSON(http.StatusServiceUnavailable, gin.H{"error": "session service unavailable"})
}

var take = redis.NewScript(`
local n = redis.call('INCR', KEYS[1])
if n == 1 then redis.call('EXPIRE', KEYS[1], 60) end
return {n, redis.call('TTL', KEYS[1])}
`)

func Limit(rdb *redis.Client, limit int64) gin.HandlerFunc {
	return func(c *gin.Context) {
		c.Request.Body = http.MaxBytesReader(c.Writer, c.Request.Body, 4096)
		// Use the peer address, never untrusted forwarding headers.
		key := "auth-limit:" + c.FullPath() + ":" + c.RemoteIP()
		values, err := take.Run(c.Request.Context(), rdb, []string{key}).Int64Slice()
		if err != nil || len(values) != 2 {
			Unavailable(c)
			return
		}
		if values[0] > limit {
			c.Header("Retry-After", strconv.FormatInt(max(1, values[1]), 10))
			c.AbortWithStatusJSON(429, gin.H{"error": "Too many attempts. Try again later."})
		}
	}
}

func Auth(secret string, rdb *redis.Client) gin.HandlerFunc {
	return func(c *gin.Context) {
		raw := strings.TrimPrefix(c.GetHeader("Authorization"), "Bearer ")
		if raw == "" {
			raw = c.Query("token")
		}
		reject := func() { c.AbortWithStatusJSON(401, gin.H{"error": "invalid or expired session"}) }
		if raw == "" {
			reject()
			return
		}
		claims := jwt.MapClaims{}
		_, err := jwt.ParseWithClaims(raw, claims, func(*jwt.Token) (any, error) { return []byte(secret), nil }, jwt.WithValidMethods([]string{"HS256"}), jwt.WithExpirationRequired())
		uid, _ := claims["user_id"].(string)
		if err != nil || uid == "" {
			reject()
			return
		}
		if room, scoped := claims["roomId"]; scoped && (c.FullPath() != "/api/mediasoup/:id" || room != c.Param("id")) {
			reject()
			return
		}
		if rdb == nil {
			Unavailable(c)
			return
		}
		ctx := c.Request.Context()
		if sid, ok := claims["sid"].(string); ok && sid != "" {
			key := "session:" + sid
			owner, err := rdb.Get(ctx, key).Result()
			if err == redis.Nil {
				reject()
				return
			}
			if err != nil {
				Unavailable(c)
				return
			}
			if owner != uid {
				reject()
				return
			}
			c.Set("session_key", key)
			c.Set("sid", sid)
		} else {
			// Keep existing logins valid until their original expiry.
			n, err := rdb.Exists(ctx, "blacklist:"+raw).Result()
			if err != nil {
				Unavailable(c)
				return
			}
			if n != 0 {
				reject()
				return
			}
			exp, _ := claims.GetExpirationTime()
			c.Set("legacy_ttl", time.Until(exp.Time))
		}
		c.Set("user_id", uid)
		c.Set("player_id", claims["player_id"])
		c.Set("username", claims["username"])
		c.Set("token_str", raw)
		c.Next()
	}
}
