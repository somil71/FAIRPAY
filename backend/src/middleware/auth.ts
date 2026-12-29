import { Request, Response, NextFunction } from "express";
import jwt from "jsonwebtoken";

const DEV_FALLBACK_SECRET = "dev-secret-change-me";
const JWT_SECRET = process.env.JWT_SECRET || DEV_FALLBACK_SECRET;

if (process.env.NODE_ENV === "production" && JWT_SECRET === DEV_FALLBACK_SECRET) {
  throw new Error("FATAL: JWT_SECRET must be set to a strong secret in production.");
}

export interface AuthRequest extends Request {
  user?: {
    address: string;
    role?: string;
  };
}

export function authMiddleware(req: AuthRequest, res: Response, next: NextFunction) {
  const token = req.cookies?.accessToken;

  if (!token) {
    if (req.method === "GET") return next();
    return res.status(401).json({ error: "Authentication required" });
  }

  try {
    const decoded = jwt.verify(token, JWT_SECRET) as { address: string; role?: string };
    req.user = decoded;
    next();
  } catch {
    return res.status(401).json({ error: "Invalid or expired token" });
  }
}

export function requireAuth(req: AuthRequest, res: Response, next: NextFunction) {
  const token = req.cookies?.accessToken;
  if (!token) {
    return res.status(401).json({ error: "Authentication required" });
  }
  try {
    const decoded = jwt.verify(token, JWT_SECRET) as { address: string; role?: string };
    req.user = decoded;
    next();
  } catch {
    return res.status(401).json({ error: "Invalid or expired token" });
  }
}

export function requireRole(...allowedRoles: string[]) {
  return (req: AuthRequest, res: Response, next: NextFunction) => {
    if (!req.user) {
      return res.status(401).json({ error: "Authentication required" });
    }
    const role = (req.user.role || "USER").toUpperCase();
    if (allowedRoles.length > 0 && !allowedRoles.includes(role) && role !== "BOTH") {
      return res.status(403).json({ error: "Insufficient role permissions" });
    }
    next();
  };
}

export function generateToken(address: string, role = "USER") {
  return jwt.sign({ address, role }, JWT_SECRET, { expiresIn: "1h" });
}

export function generateRefreshToken(address: string, role = "USER") {
  return jwt.sign({ address, role }, JWT_SECRET + "_refresh", { expiresIn: "7d" });
}
