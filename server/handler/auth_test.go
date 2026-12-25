package handler

import (
	"errors"
	"github.com/jackc/pgx/v5/pgconn"
	"testing"
)

func TestPlayerIDRetry(t *testing.T) {
	attempts := 0
	err := withPlayerID(func(id string) error {
		attempts++
		if len(id) != 4 {
			t.Fatal(id)
		}
		if attempts == 1 {
			return &pgconn.PgError{Code: "23505", ConstraintName: "users_player_id_key"}
		}
		return nil
	})
	if err != nil || attempts != 2 {
		t.Fatal(attempts, err)
	}
	conflict := &pgconn.PgError{Code: "23505", ConstraintName: "users_username_key"}
	attempts = 0
	err = withPlayerID(func(string) error { attempts++; return conflict })
	if !errors.Is(err, conflict) || attempts != 1 || !uniqueConflict(err, "users_username_key") {
		t.Fatal(attempts, err)
	}
}
