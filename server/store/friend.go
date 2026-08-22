package store

import (
	"context"
	"voicechat-server/model"

	"github.com/jackc/pgx/v5"
)

func (db *DB) GetFriendshipBetween(ctx context.Context, a, b string) (*model.Friendship, error) {
	f := &model.Friendship{}
	err := db.Pool.QueryRow(ctx,
		`SELECT id, requester_id, addressee_id, status, created_at FROM friendships
		 WHERE (requester_id=$1 AND addressee_id=$2) OR (requester_id=$2 AND addressee_id=$1)`,
		a, b,
	).Scan(&f.ID, &f.RequesterID, &f.AddresseeID, &f.Status, &f.CreatedAt)
	if err == pgx.ErrNoRows {
		return nil, nil
	}
	return f, err
}

func (db *DB) CreateFriendRequest(ctx context.Context, from, to string) (*model.Friendship, error) {
	f := &model.Friendship{}
	err := db.Pool.QueryRow(ctx,
		`INSERT INTO friendships (id, requester_id, addressee_id, status)
		 VALUES (gen_random_uuid()::text, $1, $2, 'pending')
		 RETURNING id, requester_id, addressee_id, status, created_at`,
		from, to,
	).Scan(&f.ID, &f.RequesterID, &f.AddresseeID, &f.Status, &f.CreatedAt)
	return f, err
}

func (db *DB) AcceptFriendRequest(ctx context.Context, id, userID string) error {
	tag, err := db.Pool.Exec(ctx,
		"UPDATE friendships SET status='accepted' WHERE id=$1 AND addressee_id=$2 AND status='pending'",
		id, userID,
	)
	if err != nil {
		return err
	}
	if tag.RowsAffected() == 0 {
		return pgx.ErrNoRows
	}
	return nil
}

// DeleteFriendRequest removes a pending request; works for both
// declining (by addressee) and cancelling (by requester).
func (db *DB) DeleteFriendRequest(ctx context.Context, id, userID string) error {
	tag, err := db.Pool.Exec(ctx,
		"DELETE FROM friendships WHERE id=$1 AND status='pending' AND $2 IN (requester_id, addressee_id)",
		id, userID,
	)
	if err != nil {
		return err
	}
	if tag.RowsAffected() == 0 {
		return pgx.ErrNoRows
	}
	return nil
}

func (db *DB) ListFriends(ctx context.Context, userID string) ([]model.FriendInfo, error) {
	rows, err := db.Pool.Query(ctx,
		`SELECT u.id, u.username, COALESCE(u.player_id,'')
		 FROM users u
		 JOIN friendships f
		   ON (f.requester_id = u.id AND f.addressee_id = $1)
		   OR (f.addressee_id = u.id AND f.requester_id = $1)
		 WHERE f.status = 'accepted'
		 ORDER BY u.username`,
		userID,
	)
	if err != nil {
		return nil, err
	}
	defer rows.Close()

	var friends []model.FriendInfo
	for rows.Next() {
		var u model.FriendInfo
		if err := rows.Scan(&u.UserID, &u.Username, &u.PlayerID); err != nil {
			return nil, err
		}
		friends = append(friends, u)
	}
	return friends, nil
}

func (db *DB) ListIncomingRequests(ctx context.Context, userID string) ([]model.FriendRequest, error) {
	rows, err := db.Pool.Query(ctx,
		`SELECT f.id, u.id, u.username, COALESCE(u.player_id,''), f.created_at
		 FROM friendships f
		 JOIN users u ON u.id = f.requester_id
		 WHERE f.addressee_id = $1 AND f.status = 'pending'
		 ORDER BY f.created_at DESC`,
		userID,
	)
	return scanFriendRequests(rows, err)
}

func (db *DB) ListOutgoingRequests(ctx context.Context, userID string) ([]model.FriendRequest, error) {
	rows, err := db.Pool.Query(ctx,
		`SELECT f.id, u.id, u.username, COALESCE(u.player_id,''), f.created_at
		 FROM friendships f
		 JOIN users u ON u.id = f.addressee_id
		 WHERE f.requester_id = $1 AND f.status = 'pending'
		 ORDER BY f.created_at DESC`,
		userID,
	)
	return scanFriendRequests(rows, err)
}

func scanFriendRequests(rows pgx.Rows, err error) ([]model.FriendRequest, error) {
	if err != nil {
		return nil, err
	}
	defer rows.Close()

	var list []model.FriendRequest
	for rows.Next() {
		var r model.FriendRequest
		if err := rows.Scan(&r.ID, &r.User.UserID, &r.User.Username, &r.User.PlayerID, &r.CreatedAt); err != nil {
			return nil, err
		}
		list = append(list, r)
	}
	return list, nil
}

func (db *DB) RemoveFriend(ctx context.Context, userID, otherUserID string) error {
	tag, err := db.Pool.Exec(ctx,
		`DELETE FROM friendships
		 WHERE status = 'accepted'
		   AND ((requester_id=$1 AND addressee_id=$2) OR (requester_id=$2 AND addressee_id=$1))`,
		userID, otherUserID,
	)
	if err != nil {
		return err
	}
	if tag.RowsAffected() == 0 {
		return pgx.ErrNoRows
	}
	return nil
}

func (db *DB) GetUserByPlayerIDOrUsername(ctx context.Context, query string) (*model.User, error) {
	u := &model.User{}
	err := db.Pool.QueryRow(ctx,
		"SELECT id, COALESCE(player_id,''), username, password_hash, created_at FROM users WHERE username=$1 OR UPPER(player_id)=UPPER($1)",
		query,
	).Scan(&u.ID, &u.PlayerID, &u.Username, &u.PasswordHash, &u.CreatedAt)
	if err == pgx.ErrNoRows {
		return nil, nil
	}
	return u, err
}
