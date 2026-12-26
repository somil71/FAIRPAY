import { expect } from "chai";
import { ethers } from "hardhat";

describe("ArbitrationPool", function () {
  let pool: any, rep: any;
  let owner: any, arb: any;

  beforeEach(async function () {
    [owner, arb] = await ethers.getSigners();
    
    const Pool = await ethers.getContractFactory("ArbitrationPool");
    pool = await Pool.deploy();
    
    const Rep = await ethers.getContractFactory("ReputationNFT");
    rep = await Rep.deploy(await pool.getAddress());
    
    await pool.setReputationNFT(await rep.getAddress());
  });

  it("Should allow registration and assignment", async function () {
    await pool.connect(arb).register(1, ["Code"]);
    
    await pool.grantRole(await pool.ESCROW_ROLE(), owner.address);
    const assigned = await pool.assignArbitrator.staticCall(1);
    expect(assigned).to.equal(arb.address);
    await expect(pool.assignArbitrator(1))
      .to.emit(pool, "ArbitratorAssigned")
      .withArgs(arb.address, 1);
  });

  it("Should use fallbackArbitrator when pool has no active arbitrators", async function () {
    await pool.grantRole(await pool.ESCROW_ROLE(), owner.address);
    await pool.setFallbackArbitrator(owner.address);
    const assigned = await pool.assignArbitrator.staticCall(42);
    expect(assigned).to.equal(owner.address);
    await expect(pool.assignArbitrator(42))
      .to.emit(pool, "ArbitratorAssigned")
      .withArgs(owner.address, 42);
  });
});
